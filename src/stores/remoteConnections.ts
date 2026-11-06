import { defineStore } from 'pinia'
import { toRaw } from 'vue'

import { errorMessage, ipcErrorCode, isNonFailureOperation, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import {
  isRemotePort, isRemoteProtocolText, isRemoteRepositoryPath, isRemoteSshLabel,
  REMOTE_CONNECT_COPY, REMOTE_CONNECT_FAILURE_COPY, REMOTE_CONNECT_MESSAGE_PREFIX, REMOTE_DISCONNECT_COPY, REMOTE_CONNECT_LIMITS, REMOTE_CONNECT_SCHEMA_VERSION,
  REMOTE_HOST_SPECS_SCHEMA_VERSION, REMOTE_REPOSITORY_LISTENER_TASK_KEY, REMOTE_RESOURCE_STAGING_CANCEL_REASON,
  SSH_CONFIG_PORT,
  remoteConnectFailureCleanupDetail,
  remoteConnectFailureDetails, remoteDisconnectMessageKey, remoteRecentRepositoryKey, remoteRecentRepositoryUri,
} from '@/constants/remoteConnect'
import { isRemoteRepository, remoteInvalidationAllowed } from '@/composables/remoteRepositoryEvents'
import { remoteLossDetails } from '@/composables/remoteConnectionPresentation'
import { BACKGROUND_TASK_JOB_NOT_FOUND_CODE } from '@/constants/backgroundTasks'
import { REMOTE_CONSENT_COPY, remoteDeploymentConsentKey } from '@/constants/remoteDeploymentConsent'
import { REPOSITORY_TAB_KIND } from '@/constants/workspace'
import { REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, REPOSITORY_SESSION_ERROR_CODE } from '@/constants/repositoryRefresh'
import { useMessagesStore } from '@/stores/messages'
import { retryAlways, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import type { RepositoryTabState } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/api/ipcCommands'
import type {
  InvalidationKind, JobId, RemoteConnectFailure, RemoteConnectIntent, RemoteConnectionCatalog,
  RemoteDisconnectReason, RemoteHostSpecs, RemoteLossCause, RemoteRepositoryEvent,
  ResourceBundleStatus,
} from '@/types/generated/bindings'

function publishStagingFailure(job: JobId, text: string): void {
  useMessagesStore().add({ key: `${job.queryKey}:${text}`, severity: 'error',
    source: REMOTE_CONNECT_COPY.stagingResources, text })
}

function cancelResourceStaging(job: JobId): void {
  void commands.cancelJob({ job, reason: REMOTE_RESOURCE_STAGING_CANCEL_REASON }).then(result => {
    if (result.status === 'error' && result.error.code !== BACKGROUND_TASK_JOB_NOT_FOUND_CODE) {
      publishStagingFailure(job, errorMessage(result.error, REMOTE_CONNECT_COPY.stagingCancelFailed))
    }
  }, (reason: unknown) => publishStagingFailure(job, errorMessage(reason, REMOTE_CONNECT_COPY.stagingCancelFailed)))
}

async function trackResourceStaging(catalog: RemoteConnectionCatalog): Promise<void> {
  const job = catalog.resourceStagingJob
  try {
    const result = await commands.getJobProgress(job)
    if (result.status === 'error') {
      if (result.error.code !== BACKGROUND_TASK_JOB_NOT_FOUND_CODE) {
        publishStagingFailure(job, errorMessage(result.error, REMOTE_CONNECT_COPY.stagingUntracked))
      }
      return
    }
  } catch (reason: unknown) {
    publishStagingFailure(job, errorMessage(reason, REMOTE_CONNECT_COPY.stagingUntracked))
    return
  }
  const tasks = useBackgroundTasksStore()
  const task = tasks.begin({ phase: 'running', kind: 'component-progress', job,
    subject: REMOTE_CONNECT_COPY.stagingResources, identityKey: job.queryKey,
    cancel: () => cancelResourceStaging(job) })
  tasks.submitted(task, job, () => undefined)
}

export interface RemoteConnectDraft {
  host: string
  user: string
  port: number
  path: string
  label: string
}

export type RemoteConnectionHealth =
  | { status: 'connected' }
  | { status: 'invalidated'; kind: InvalidationKind }
  | { status: 'reconnecting' }
  | { status: 'disconnected'; reason: RemoteDisconnectReason; cause: RemoteLossCause | null }

export interface RemoteConnectionRecord {
  endpoint: string
  host: string
  user: string | null
  port: number
  path: string
  label: string
  sessionId: string
  incarnation: string
  daemonVersion: string
  resourceBundleStatus: ResourceBundleStatus
  health: RemoteConnectionHealth
}

const RESOURCE_BUNDLE_STATUSES = new Set<ResourceBundleStatus>(['unknown', 'missing', 'failedVerification', 'available'])
const NO_REMOTE_USER = ''
const TRANSPORT_LOST_REASON: RemoteDisconnectReason = 'transportLost'
const REMOTE_WINDOW_REGISTRATION_MESSAGE_KEY = 'remote-window-registration'
const REMOTE_WINDOW_CLOSE_MESSAGE_KEY = 'remote-window-close'

function catalogResourceBundleStatus(catalog: RemoteConnectionCatalog): ResourceBundleStatus | null {
  const status = (catalog as RemoteConnectionCatalog & { resourceBundleStatus?: ResourceBundleStatus }).resourceBundleStatus
  return status !== undefined && RESOURCE_BUNDLE_STATUSES.has(status) ? status : null
}

export function hasFailedBundleVerification(catalog: RemoteConnectionCatalog): boolean {
  return catalogResourceBundleStatus(catalog) === 'failedVerification'
}

function publishConnectFailure(messages: ReturnType<typeof useMessagesStore>, draft: RemoteConnectDraft, message: string,
  reviewApproval: (() => void) | null = null, code = REMOTE_SESSION_UNAVAILABLE_ERROR_CODE,
  detail: string | null = null): void {
  if (isNonFailureOperation({ code }) || isTransientBusy({ code })) return
  const subject = connectSubject(draft)
  messages.add({ key: remoteConnectMessageKey(draft),
    identity: { kind: 'remote-connect', subject }, severity: 'error',
    failure: { kind: 'remote-connect', code, repository: draft.path },
    source: REMOTE_CONNECT_COPY.connectFailed, text: message, detail: detail ?? undefined,
    action: reviewApproval === null ? undefined
      : { label: REMOTE_CONNECT_COPY.reviewApproval, identity: remoteConnectMessageKey(draft),
        run: async () => { reviewApproval() } } })
}

function connectSubject(draft: RemoteConnectDraft): string {
  return JSON.stringify([draft.host, draft.user, draft.port, draft.path])
}

function remoteConnectMessageKey(draft: RemoteConnectDraft): string {
  return `${REMOTE_CONNECT_MESSAGE_PREFIX}${connectSubject(draft)}`
}

function bundleFailureKey(host: string, user: string | null, port: number): string {
  return `remote-consent:bundle:${remoteDeploymentConsentKey({ host, user, port })}`
}

function publishBundleVerificationFailure(messages: ReturnType<typeof useMessagesStore>,
  host: string, user: string | null, port: number): void {
  messages.add({ key: bundleFailureKey(host, user, port),
    severity: 'error', source: REMOTE_CONSENT_COPY.title,
    text: REMOTE_CONSENT_COPY.containedFailedVerification })
}

function publishDisconnect(record: RemoteConnectionRecord): void {
  const health = record.health
  if (health.status !== 'disconnected') return
  const subject = record.endpoint
  useMessagesStore().add({ key: remoteDisconnectMessageKey(subject),
    identity: { kind: 'remote-disconnect', subject }, severity: 'error',
    failure: { kind: 'remote-disconnect', code: REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, repository: subject },
    source: record.host, text: REMOTE_DISCONNECT_COPY[health.reason](record.host),
    detail: health.cause === null ? undefined : remoteLossDetails(health.cause),
    action: { label: REMOTE_DISCONNECT_COPY.connectAgain, identity: remoteDisconnectMessageKey(subject),
      run: async () => { await useRemoteConnectionsStore().reconnectAndOpen(subject) } } }, { replace: true })
}

// see NGG-244: host specs are keyed by connection identity (host/user/port),
// not by endpoint - siblings on the same daemon session share one probe
// instead of refetching per repository path.
export type RemoteHostSpecsState =
  | { status: 'unknown' }
  | { status: 'loading' }
  | { status: 'loaded'; specs: RemoteHostSpecs }
  | { status: 'failed'; message: string }

function hostSpecsKey(host: string, user: string | null, port: number): string {
  return `${user ?? NO_REMOTE_USER}@${host}:${port}`
}

export type RemoteConnectValidationField = 'host' | 'user' | 'port' | 'path' | 'label' | 'payload'

export interface RemoteConnectValidationFailure {
  field: RemoteConnectValidationField
  message: string
}

function validateDraft(draft: RemoteConnectDraft): RemoteConnectValidationFailure | null {
  if (!isRemoteSshLabel(draft.host, REMOTE_CONNECT_LIMITS.hostBytes)) {
    return { field: 'host', message: REMOTE_CONNECT_COPY.hostInvalid }
  }
  if (draft.user.length > 0 && !isRemoteSshLabel(draft.user, REMOTE_CONNECT_LIMITS.userBytes)) {
    return { field: 'user', message: REMOTE_CONNECT_COPY.userInvalid }
  }
  if (draft.port !== SSH_CONFIG_PORT && !isRemotePort(draft.port)) return { field: 'port', message: REMOTE_CONNECT_COPY.portInvalid }
  if (!isRemoteRepositoryPath(draft.path)) return { field: 'path', message: REMOTE_CONNECT_COPY.pathInvalid }
  if (!isRemoteProtocolText(draft.label)) return { field: 'label', message: REMOTE_CONNECT_COPY.labelInvalid }
  return null
}

function buildIntent(draft: RemoteConnectDraft): RemoteConnectIntent {
  return {
    schemaVersion: REMOTE_CONNECT_SCHEMA_VERSION,
    host: draft.host,
    user: draft.user.length > 0 ? draft.user : null,
    port: draft.port,
    repository: { label: draft.label, path: draft.path },
  }
}

function payloadTooLarge(intent: RemoteConnectIntent): boolean {
  return new TextEncoder().encode(JSON.stringify(intent)).length > REMOTE_CONNECT_LIMITS.payloadBytes
}

// see NGG-244: a Promise never belongs in reactive Pinia state (mirrors the
// repositoryRefreshes WeakMap in stores/repository.ts) - keep it out-of-band.
const windowRegistrations = new WeakMap<object, Promise<boolean>>()
const windowClosures = new WeakMap<object, Promise<void>>()
const earlyEvents = new WeakMap<object, RemoteRepositoryEvent[]>()
const failureClaims = new WeakMap<object, Map<string, RemoteFailureClaim>>()
const MAX_EARLY_EVENTS = 16

export interface RemoteFailureClaim {
  endpoint: string
  draftKey: string
  boundEndpoints: Set<string>
  message: string | null
  code: string | null
  detail: string | null
}

function draftFailureKey(draft: RemoteConnectDraft): string {
  return JSON.stringify([draft.host, draft.user, draft.port, draft.path])
}

function claimsFor(store: object): Map<string, RemoteFailureClaim> {
  const owner = toRaw(store)
  let claims = failureClaims.get(owner)
  if (claims === undefined) {
    claims = new Map()
    failureClaims.set(owner, claims)
  }
  return claims
}

function claimForDraft(store: object, draft: RemoteConnectDraft): RemoteFailureClaim | undefined {
  const key = draftFailureKey(draft)
  return [...claimsFor(store).values()].find(candidate => candidate.draftKey === key)
}

function captureDraftFailure(store: object, draft: RemoteConnectDraft, message: string,
  code = REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, detail: string | null = null): boolean {
  const claim = claimForDraft(store, draft)
  if (claim === undefined) return false
  if (claim.message === null) {
    claim.message = message
    claim.code = code
    claim.detail = detail
  }
  return true
}

function captureRecordFailure(store: object, record: RemoteConnectionRecord, message: string): boolean {
  const claim = [...claimsFor(store).values()].find(candidate => candidate.endpoint === record.endpoint
    || candidate.boundEndpoints.has(record.endpoint))
  if (claim === undefined) return false
  if (claim.message === null) {
    claim.message = message
    claim.code = REMOTE_SESSION_UNAVAILABLE_ERROR_CODE
  }
  return true
}

function captureRegistrationFailure(store: object, message: string,
  code = REMOTE_SESSION_UNAVAILABLE_ERROR_CODE): boolean {
  const claims = claimsFor(store)
  for (const claim of claims.values()) {
    if (claim.message === null) {
      claim.message = message
      claim.code = code
    }
  }
  return claims.size > 0
}

interface RemoteConnectionsState {
  connections: Record<string, RemoteConnectionRecord>
  hostSpecs: Record<string, RemoteHostSpecsState>
  connecting: boolean
  windowRegistered: boolean
  windowRegistrationGeneration: number
  validationFailure: RemoteConnectValidationFailure | null
  connectFailure: RemoteConnectFailure | null
  failureMessage: string | null
  failureDetail: string | null
}
export const useRemoteConnectionsStore = defineStore('remoteConnections', {
  state: (): RemoteConnectionsState => ({
    connections: {},
    hostSpecs: {},
    connecting: false,
    windowRegistered: false,
    windowRegistrationGeneration: 0,
    validationFailure: null,
    connectFailure: null,
    failureMessage: null,
    failureDetail: null,
  }),
  getters: {
    recordFor(state) {
      return (endpoint: string | null): RemoteConnectionRecord | null =>
        endpoint === null ? null : state.connections[endpoint] ?? null
    },
    endpointForRecent(state) {
      return (path: string): string | null => {
        const existing = state.connections[path]
        if (existing !== undefined && existing.health.status !== 'disconnected') return path
        const key = remoteRecentRepositoryKey(path)
        if (key === null) return null
        const record = Object.values(state.connections).find(candidate => remoteRecentRepositoryKey(remoteRecentRepositoryUri({
          host: candidate.host, user: candidate.user ?? NO_REMOTE_USER, port: candidate.port,
          path: candidate.path, label: candidate.label,
        })) === key && candidate.health.status !== 'disconnected')
        return record?.endpoint ?? null
      }
    },
    lostRecordForRecent(state) {
      return (path: string): RemoteConnectionRecord | null => {
        const key = remoteRecentRepositoryKey(path)
        const matches = Object.values(state.connections).filter(candidate => candidate.endpoint === path
          || key !== null && remoteRecentRepositoryKey(remoteRecentRepositoryUri({
            host: candidate.host, user: candidate.user ?? NO_REMOTE_USER, port: candidate.port,
            path: candidate.path, label: candidate.label,
          })) === key)
        return matches.every(candidate => candidate.health.status === 'disconnected')
          ? matches.find(candidate => candidate.health.status === 'disconnected'
            && candidate.health.reason === TRANSPORT_LOST_REASON) ?? null
          : null
      }
    },
    // see NGG-244: siblings are other repositories bound to the same daemon
    // session - the honest, IPC-backed proxy for "active worktree count".
    sessionSiblings(state) {
      return (endpoint: string): RemoteConnectionRecord[] => {
        const record = state.connections[endpoint]
        if (record === undefined) return []
        return Object.values(state.connections)
          .filter((candidate) => candidate.sessionId === record.sessionId && candidate.endpoint !== endpoint)
      }
    },
    // see NGG-244: explicit unknown/loading/failed states - never a silent
    // default when the record or the probe result is absent.
    hostSpecsFor(state) {
      return (endpoint: string): RemoteHostSpecsState => {
        const record = state.connections[endpoint]
        if (record === undefined) return { status: 'unknown' }
        return state.hostSpecs[hostSpecsKey(record.host, record.user, record.port)] ?? { status: 'unknown' }
      }
    },
  },
  actions: {
    claimReopenFailure(endpoint: string, draft: RemoteConnectDraft): RemoteFailureClaim | null {
      const claims = claimsFor(this)
      const draftKey = draftFailureKey(draft)
      if (claims.has(endpoint) || [...claims.values()].some(claim => claim.draftKey === draftKey)) return null
      const claim: RemoteFailureClaim = { endpoint, draftKey, boundEndpoints: new Set(), message: null, code: null, detail: null }
      claims.set(endpoint, claim)
      return claim
    },
    releaseReopenFailure(claim: RemoteFailureClaim): void {
      const claims = claimsFor(this)
      if (claims.get(claim.endpoint) === claim) claims.delete(claim.endpoint)
    },
    reportListenerFailure(): void {
      const tasks = useBackgroundTasksStore()
      const taskId = tasks.begin({ kind: 'component-progress', phase: 'running',
        subject: REMOTE_CONNECT_COPY.notificationsUnavailable, identityKey: REMOTE_REPOSITORY_LISTENER_TASK_KEY })
      tasks.finishClone(taskId, 'failed', REMOTE_CONNECT_COPY.notificationsUnavailable)
    },
    async ensureWindowRegistered(): Promise<boolean> {
      const messages = useMessagesStore()
      if (this.windowRegistered) return true
      const pending = windowRegistrations.get(toRaw(this))
      if (pending !== undefined) return pending
      const generation = ++this.windowRegistrationGeneration
      const closing = windowClosures.get(toRaw(this))
      const attempt = (async (): Promise<boolean> => {
        try {
          if (closing !== undefined) await closing
          if (generation !== this.windowRegistrationGeneration) return false
          const result = await retryTransientRead(() => commands.registerWindow())
          if (generation !== this.windowRegistrationGeneration) return false
          if (result.status === 'error') {
            this.failureMessage = result.error.message
            if (!captureRegistrationFailure(this, result.error.message, result.error.code)
              && !isTransientBusy(result.error)) messages.add({
              key: REMOTE_WINDOW_REGISTRATION_MESSAGE_KEY, severity: 'error',
              failure: { kind: 'remote-connect', code: result.error.code },
              source: REMOTE_CONNECT_COPY.registrationFailed, text: result.error.message })
            return false
          }
          this.windowRegistered = true
          useMessagesStore().dismissKey(REMOTE_WINDOW_REGISTRATION_MESSAGE_KEY)
          return true
        } catch (reason: unknown) {
          this.failureMessage = errorMessage(reason, REMOTE_CONNECT_COPY.registrationFailed)
          if (generation === this.windowRegistrationGeneration
            && !captureRegistrationFailure(this, this.failureMessage, ipcErrorCode(reason))
            && !isTransientBusy(reason)) messages.add({
            key: REMOTE_WINDOW_REGISTRATION_MESSAGE_KEY, severity: 'error', source: REMOTE_CONNECT_COPY.registrationFailed,
            text: this.failureMessage, failure: { kind: 'remote-connect', code: ipcErrorCode(reason) } })
          return false
        }
      })()
      windowRegistrations.set(toRaw(this), attempt)
      void attempt.then(() => {
        if (windowRegistrations.get(toRaw(this)) === attempt) windowRegistrations.delete(toRaw(this))
      })
      return attempt
    },
    async connect(draft: RemoteConnectDraft, options: {
      reviewApproval?: (code: 'consentMissing' | 'consentArtifactUnapproved') => void } = {}): Promise<RemoteConnectionCatalog | null> {
      if (this.connecting) return null
      const messages = useMessagesStore()
      this.validationFailure = null
      this.connectFailure = null
      this.failureMessage = null
      this.failureDetail = null
      const failure = validateDraft(draft)
      if (failure !== null) {
        this.validationFailure = failure
        this.failureMessage = failure.message
        if (!captureDraftFailure(this, draft, failure.message)) publishConnectFailure(messages, draft, failure.message)
        return null
      }
      const intent = buildIntent(draft)
      if (payloadTooLarge(intent)) {
        this.validationFailure = { field: 'payload', message: REMOTE_CONNECT_COPY.payloadTooLarge }
        this.failureMessage = REMOTE_CONNECT_COPY.payloadTooLarge
        if (!captureDraftFailure(this, draft, REMOTE_CONNECT_COPY.payloadTooLarge)) {
          publishConnectFailure(messages, draft, REMOTE_CONNECT_COPY.payloadTooLarge)
        }
        return null
      }
      this.connecting = true
      try {
        const registered = await this.ensureWindowRegistered()
        if (!registered) return null
        const generation = this.windowRegistrationGeneration
        const result = await retryTransientRead(() => commands.connect(intent))
        if (generation !== this.windowRegistrationGeneration || !this.windowRegistered) return null
        if (result.status === 'error') {
          this.connectFailure = result.error.remoteConnect ?? null
          const message = this.connectFailure === null || this.connectFailure.code === 'resourceDirectoryUnavailable'
            ? result.error.message : remoteConnectFailureDetails(this.connectFailure)
          this.failureMessage = message
          const detail = this.connectFailure === null || this.connectFailure.code === 'resourceDirectoryUnavailable'
            ? null : remoteConnectFailureCleanupDetail(this.connectFailure)
          this.failureDetail = detail
          if (!captureDraftFailure(this, draft, message, this.connectFailure?.code ?? result.error.code, detail)) {
            const code = this.connectFailure?.code
            const reviewApproval = options.reviewApproval
            const review = reviewApproval !== undefined
              && (code === 'consentMissing' || code === 'consentArtifactUnapproved')
              ? () => reviewApproval(code) : null
            publishConnectFailure(messages, draft, message, review, result.error.code, detail)
          }
          return null
        }
        const connectedResourceBundleStatus = catalogResourceBundleStatus(result.data)
        if (connectedResourceBundleStatus === null) throw new Error(REMOTE_CONNECT_FAILURE_COPY.invalidCatalog)
        if (connectedResourceBundleStatus === 'failedVerification'
          && !captureDraftFailure(this, draft, REMOTE_CONSENT_COPY.containedFailedVerification)) {
          publishBundleVerificationFailure(messages, draft.host, intent.user, draft.port)
        } else messages.dismissKey(bundleFailureKey(draft.host, intent.user, draft.port))
        for (const repository of result.data.repositories) {
          claimForDraft(this, draft)?.boundEndpoints.add(repository.endpoint)
          this.connections[repository.endpoint] = {
            endpoint: repository.endpoint,
            host: draft.host,
            user: intent.user,
            port: draft.port,
            path: draft.path,
            label: repository.label,
            sessionId: result.data.sessionId,
            incarnation: result.data.incarnation,
            daemonVersion: result.data.daemonVersion,
            resourceBundleStatus: connectedResourceBundleStatus,
            health: { status: 'connected' },
          }
        }
        let catalog = result.data
        const pending = earlyEvents.get(toRaw(this)) ?? []
        earlyEvents.delete(toRaw(this))
        for (const event of pending) {
          this.applyEvent(event)
          if (event.event.type === 'reconnected') {
            const binding = event.event.catalog.repositories[0]
            if (binding !== undefined && this.connections[binding.endpoint] !== undefined) {
              catalog = event.event.catalog
            }
          }
        }
        messages.dismissKey(remoteConnectMessageKey(draft))
        void trackResourceStaging(result.data)
        return catalog
      } catch (reason: unknown) {
        this.failureMessage = errorMessage(reason, REMOTE_CONNECT_COPY.connectFailed)
        if (!captureDraftFailure(this, draft, this.failureMessage, ipcErrorCode(reason))) {
          publishConnectFailure(messages, draft, this.failureMessage, null, ipcErrorCode(reason))
        }
        return null
      } finally {
        this.connecting = false
        earlyEvents.delete(toRaw(this))
      }
    },
    // see NGG-264: there is no session-resume IPC - this always opens a brand
    // new remote session with the same connection details, never the old one.
    async connectAgain(endpoint: string): Promise<RemoteConnectionCatalog | null> {
      const record = this.connections[endpoint]
      if (record === undefined) return null
      const catalog = await this.connect({ host: record.host, user: record.user ?? NO_REMOTE_USER, port: record.port, path: record.path, label: record.label })
      return catalog
    },
    async reconnectAndOpen(endpoint: string): Promise<void> {
      const record = this.connections[endpoint]
      if (record === undefined || this.connecting) return
      const tab = useWorkspaceStore().repositoryTabFor(endpoint)
      const repository = useRepositoryStore()
      const state = tab === null ? null : repository.resolveTab(tab.id)?.state
      const refused = record.health.status === 'connected' && state?.repoPath === endpoint
        && (state.error?.code === REPOSITORY_SESSION_ERROR_CODE
          || state.refreshError?.code === REPOSITORY_SESSION_ERROR_CODE)
      if (record.health.status !== 'disconnected' && !refused) return
      const recentPath = tab?.kind === REPOSITORY_TAB_KIND ? tab.recentPath ?? null : null
      const { useRecentRepositories } = await import('@/stores/recentRepositories')
      if (!refused && recentPath !== null && useRecentRepositories().repositories.some(entry => entry.path === recentPath)) {
        const { useDashboardRepositoriesStore } = await import('@/stores/dashboardRepositories')
        if (await useDashboardRepositoriesStore().retryRemoteRecent(recentPath, endpoint)) {
          useMessagesStore().dismissKey(remoteDisconnectMessageKey(endpoint))
        }
        return
      }
      const draft = { host: record.host, user: record.user ?? NO_REMOTE_USER, port: record.port, path: record.path, label: record.label }
      const claim = this.claimReopenFailure(endpoint, draft)
      if (claim === null) return
      const tasks = useBackgroundTasksStore()
      const messages = useMessagesStore()
      const workspace = useWorkspaceStore()
      let reboundEndpoint: string | null = null
      let reboundState: RepositoryTabState | null = null
      const restoreTab = (): void => {
        if (reboundEndpoint === null || reboundState === null || tab === null) return
        if (workspace.rebindRemoteEndpoint(reboundEndpoint, endpoint).includes(tab.id)) {
          repository.restoreRemoteReopenState(tab.id, reboundState)
        }
        reboundEndpoint = null
        reboundState = null
      }
      const task = tasks.begin({ phase: 'running', kind: 'component-progress', repoPath: endpoint,
        subject: REMOTE_CONNECT_COPY.connecting, identityKey: endpoint })
      const fail = (message: string, code?: string, detail: string | null = null): void => {
        restoreTab()
        tasks.fail(task, message, retryAlways(() => { void this.reconnectAndOpen(endpoint) }), false, code)
        messages.add({ key: remoteDisconnectMessageKey(endpoint),
          identity: { kind: 'remote-disconnect', subject: endpoint },
          failure: { kind: 'remote-disconnect', code, repository: endpoint }, severity: 'error',
          source: record.host, text: message, detail: detail ?? undefined,
          action: { label: REMOTE_DISCONNECT_COPY.connectAgain, identity: remoteDisconnectMessageKey(endpoint),
            run: async () => { await this.reconnectAndOpen(endpoint) } } }, { replace: true })
      }
      try {
        const catalog = await this.connectAgain(endpoint)
        const binding = catalog?.repositories[0]
        if (binding === undefined || claim.message !== null) {
          fail(claim.message ?? this.failureMessage ?? REMOTE_CONNECT_COPY.connectFailed, this.connectFailure?.code,
            claim.message === null ? this.failureDetail : claim.detail)
          return
        }
        const connected = this.recordFor(binding.endpoint)
        if (connected === null || connected.health.status !== 'connected'
          || (connected.sessionId === record.sessionId && connected.incarnation === record.incarnation)) {
          fail(REMOTE_CONNECT_COPY.connectFailed)
          return
        }
        if (tab !== null) {
          const state = repository.captureRemoteReopenState(tab.id, endpoint)
          if (workspace.repositoryTabFor(binding.endpoint) !== null
            || state === null || !workspace.rebindRemoteEndpoint(endpoint, binding.endpoint).includes(tab.id)) {
            fail(REMOTE_CONNECT_COPY.connectFailed)
            return
          }
          reboundEndpoint = binding.endpoint
          reboundState = state
        }
        const { useRepositoryNavigation } = await import('@/composables/useRepositoryNavigation')
        const opened = await useRepositoryNavigation().openPath(binding.endpoint, null, { publishFailure: false })
        if (opened.status === 'unavailable' || claim.message !== null || connected.health.status !== 'connected') {
          fail(claim.message ?? (opened.status === 'unavailable' ? opened.error?.message : null)
            ?? REMOTE_CONNECT_COPY.connectFailed, opened.status === 'unavailable' ? opened.error?.code : undefined)
          return
        }
        if (opened.status === 'pending') {
          const tab = useWorkspaceStore().repositoryTabFor(binding.endpoint)
          const pendingLoad = tab === null ? null : repository.pendingRepositoryLoad(tab.id)
          const loaded = pendingLoad === null ? null : await pendingLoad
          const state = tab === null ? null : repository.resolveTab(tab.id)?.state
          if (pendingLoad === null && state?.loadState !== 'ready') {
            restoreTab()
            tasks.abandon(task)
            return
          }
          const current = this.recordFor(binding.endpoint)
          if (loaded?.status === 'unavailable' || claim.message !== null
            || current?.health.status !== 'connected'
            || current.sessionId !== connected.sessionId || current.incarnation !== connected.incarnation
            || state?.repoPath !== binding.endpoint || state.loadState !== 'ready' || state.error !== null) {
            fail(claim.message ?? (loaded?.status === 'unavailable' ? loaded.error?.message : null)
              ?? REMOTE_CONNECT_COPY.connectFailed,
            loaded?.status === 'unavailable' ? loaded.error?.code : undefined)
            return
          }
        }
        tasks.settle(task)
        messages.dismissKey(remoteDisconnectMessageKey(endpoint))
        if (refused) {
          delete this.connections[endpoint]
          for (const item of messages.items) {
            if (item.failure?.repository === endpoint && item.failure.code === REPOSITORY_SESSION_ERROR_CODE
              && (item.failure.kind === 'repository-load' || item.failure.kind === 'repository-status')) {
              messages.dismiss(item.id)
            }
          }
          for (const failure of tasks.failures) {
            if (failure.repoPath === endpoint
              && (failure.kind === 'repository-load' || failure.kind === 'repository-status')) tasks.dismiss(failure.id)
          }
        }
      } catch (reason: unknown) {
        fail(errorMessage(reason, REMOTE_CONNECT_COPY.connectFailed))
      } finally {
        this.releaseReopenFailure(claim)
      }
    },
    applyEvent(event: RemoteRepositoryEvent): void {
      const record = this.connections[event.endpoint]
      if (record === undefined) {
        if (this.connecting) {
          const pending = earlyEvents.get(toRaw(this)) ?? []
          if (pending.length < MAX_EARLY_EVENTS) earlyEvents.set(toRaw(this), [...pending, event])
        }
        return
      }
      if (record.health.status === 'disconnected'
        || record.sessionId !== event.sessionId || record.incarnation !== event.incarnation) return
      if (event.event.type === 'reconnecting') {
        record.health = { status: 'reconnecting' }
        return
      }
      if (event.event.type === 'reconnected') {
        const binding = event.event.catalog.repositories[0]
        const resourceBundleStatus = catalogResourceBundleStatus(event.event.catalog)
        if (event.event.catalog.repositories.length !== 1 || binding === undefined
          || binding.label !== record.label || this.connections[binding.endpoint] !== undefined
          || resourceBundleStatus === null) {
          record.health = { status: 'disconnected', reason: TRANSPORT_LOST_REASON, cause: null }
          const message = REMOTE_DISCONNECT_COPY[record.health.reason](record.host)
          if (!captureRecordFailure(this, record, message)) publishDisconnect(record)
          return
        }
        const workspace = useWorkspaceStore()
        if (workspace.repositoryTabFor(event.endpoint) !== null
          && workspace.repositoryTabFor(binding.endpoint) !== null) {
          record.health = { status: 'disconnected', reason: TRANSPORT_LOST_REASON, cause: null }
          const message = REMOTE_DISCONNECT_COPY[record.health.reason](record.host)
          if (!captureRecordFailure(this, record, message)) publishDisconnect(record)
          return
        }
        const tabs = workspace.rebindRemoteEndpoint(event.endpoint, binding.endpoint)
        const claim = [...claimsFor(this).values()].find(candidate => candidate.endpoint === event.endpoint
          || candidate.boundEndpoints.has(event.endpoint))
        claim?.boundEndpoints.add(binding.endpoint)
        delete this.connections[event.endpoint]
        this.connections[binding.endpoint] = {
          ...record, endpoint: binding.endpoint, sessionId: event.event.catalog.sessionId,
          incarnation: event.event.catalog.incarnation, daemonVersion: event.event.catalog.daemonVersion,
          resourceBundleStatus,
          health: { status: 'connected' },
        }
        if (resourceBundleStatus === 'failedVerification'
          && !captureRecordFailure(this, record, REMOTE_CONSENT_COPY.containedFailedVerification)) {
          publishBundleVerificationFailure(useMessagesStore(), record.host, record.user, record.port)
        } else useMessagesStore().dismissKey(bundleFailureKey(record.host, record.user, record.port))
        const repository = useRepositoryStore()
        for (const tab of tabs) {
          void repository.loadRepository(binding.endpoint, tab)
        }
        return
      }
      if (event.event.type === 'disconnected') {
        record.health = { status: 'disconnected', reason: event.event.reason, cause: event.event.cause }
          const message = REMOTE_DISCONNECT_COPY[record.health.reason](record.host)
        if (!captureRecordFailure(this, record, message)) publishDisconnect(record)
      } else if (remoteInvalidationAllowed(record.health.status)) {
        record.health = { status: 'invalidated', kind: event.event.kind }
      }
    },
    // see NGG-244: called by useRepositoryAutoRefresh once the refresh an
    // invalidation triggered has settled. Only clears 'invalidated' - a
    // 'disconnected' status set meanwhile (or already 'connected') wins.
    settleSync(endpoint: string): void {
      const record = this.connections[endpoint]
      if (record === undefined || record.health.status !== 'invalidated') return
      record.health = { status: 'connected' }
    },
    // see NGG-244: probes CPU/RAM/kernel for the connection's host identity.
    // Skips only a probe already in flight for that identity - a prior
    // 'failed' or 'loaded' result is always eligible for a fresh retry.
    async loadHostSpecs(endpoint: string): Promise<void> {
      const record = this.connections[endpoint]
      if (record === undefined) return
      const messages = useMessagesStore()
      const key = hostSpecsKey(record.host, record.user, record.port)
      if (this.hostSpecs[key]?.status === 'loading') return
      this.hostSpecs[key] = { status: 'loading' }
      try {
        const result = await commands.remoteHostSpecs({
          schemaVersion: REMOTE_HOST_SPECS_SCHEMA_VERSION,
          host: record.host,
          user: record.user,
          port: record.port,
        })
        this.hostSpecs[key] = result.status === 'error'
          ? { status: 'failed', message: result.error.message }
          : { status: 'loaded', specs: result.data }
        if (result.status === 'error') messages.add({ key: `remote-host-specs:${key}`,
          severity: 'error', source: REMOTE_CONNECT_COPY.connectFailed, text: result.error.message })
        else messages.dismissKey(`remote-host-specs:${key}`)
      } catch (reason: unknown) {
        const message = errorMessage(reason, REMOTE_CONNECT_COPY.connectFailed)
        this.hostSpecs[key] = {
          status: 'failed',
          message,
        }
        messages.add({ key: `remote-host-specs:${key}`, severity: 'error',
          source: REMOTE_CONNECT_COPY.connectFailed, text: message })
      }
    },
    forget(endpoint: string): void {
      delete this.connections[endpoint]
    },
    // see NGG-298: resolves a target within the exact remote daemon session
    // and incarnation scope of the parent repository endpoint.
    resolveSessionCatalog(parentEndpoint: string, target: string): string | null {
      const parent = this.connections[parentEndpoint]
      if (parent === undefined || parent.endpoint !== parentEndpoint
        || (parent.health.status !== 'connected' && parent.health.status !== 'invalidated')) {
        return null
      }
      if (isRemoteRepository(target)) {
        const record = this.connections[target]
        if (
          record !== undefined &&
          record.endpoint === target &&
          record.sessionId === parent.sessionId &&
          record.incarnation === parent.incarnation &&
          (record.health.status === 'connected' || record.health.status === 'invalidated')
        ) {
          return record.endpoint
        }
        return null
      }
      const matching = Object.values(this.connections).filter(
        (candidate) =>
          candidate.path === target &&
          candidate.sessionId === parent.sessionId &&
          candidate.incarnation === parent.incarnation &&
          (candidate.health.status === 'connected' || candidate.health.status === 'invalidated') &&
          this.connections[candidate.endpoint] === candidate,
      )
      return matching.length === 1 && matching[0] !== undefined ? matching[0].endpoint : null
    },
    async closeWindow(): Promise<void> {
      const messages = useMessagesStore()
      this.windowRegistrationGeneration += 1
      this.windowRegistered = false
      const pending = windowRegistrations.get(toRaw(this))
      windowRegistrations.delete(toRaw(this))
      const previousClose = windowClosures.get(toRaw(this))
      const closing = (async (): Promise<void> => {
        try {
          if (previousClose !== undefined) await previousClose
          if (pending !== undefined) await pending
          const result = await commands.closeWindow()
          if (result.status === 'error') messages.add({ key: REMOTE_WINDOW_CLOSE_MESSAGE_KEY,
            severity: 'error', source: REMOTE_CONNECT_COPY.connectFailed, text: result.error.message })
          else useMessagesStore().dismissKey(REMOTE_WINDOW_CLOSE_MESSAGE_KEY)
        } catch (reason: unknown) {
          messages.add({ key: REMOTE_WINDOW_CLOSE_MESSAGE_KEY, severity: 'error',
            source: REMOTE_CONNECT_COPY.connectFailed, text: errorMessage(reason, REMOTE_CONNECT_COPY.connectFailed) })
        } finally {
          this.connections = {}
          this.windowRegistered = false
        }
      })()
      windowClosures.set(toRaw(this), closing)
      try {
        await closing
      } finally {
        if (windowClosures.get(toRaw(this)) === closing) windowClosures.delete(toRaw(this))
      }
    },
  },
})
