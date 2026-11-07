import { defineStore } from 'pinia'
import { WORKER_COPY, WORKER_LIMITS, WORKER_SUCCESS_EXIT_CODE, workerOutcomeLabel } from '@/constants/remoteWorkers'
import { isWorkerLaunch, isWorkerOutput, isWorkerProfiles, sameWorkerOrigin, workerBytes } from '@/composables/remoteWorkerEvents'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { REMOTE_CONSENT_COPY, REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY, REMOTE_CONSENT_MESSAGE_IDENTITY, REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY } from '@/constants/remoteDeploymentConsent'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { commands } from '@/api/ipcCommands'
import { cancelResourceStaging } from '@/composables/remoteResourceStaging'
import { worktreeError } from '@/composables/useWorktrees'
import { isNonFailureOperation, isSchedulerSaturated, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import type { IpcError, RemoteDeploymentTarget, RemoteWorkerOrigin, RemoteWorkerOutcome, RemoteWorkerOutputEvent, RemoteWorkerProfile } from '@/types/generated/bindings'

interface WorkerLog { sequence: number; stream: 'stdout' | 'stderr'; text: string; bytes: number }
export interface WorkerRun {
  origin: RemoteWorkerOrigin; leaseId: string; sequence: number; logs: WorkerLog[]; bytes: number
  truncated: boolean; outcome: RemoteWorkerOutcome | null; error: string | null
}
interface PendingLaunch { sessionId: string; incarnation: string; generation: number; early: Record<string, WorkerRun> }
interface ProfileState { sessionId: string; incarnation: string; profiles: RemoteWorkerProfile[]; loading: boolean; error: string | null }
function runFor(frame: RemoteWorkerOutputEvent): WorkerRun {
  return { origin: frame.origin, leaseId: frame.leaseId, sequence: 0, logs: [], bytes: 0, truncated: false, outcome: null, error: null }
}
function apply(run: WorkerRun, frame: RemoteWorkerOutputEvent): boolean {
  if (run.error !== null || !sameWorkerOrigin(run.origin, frame.origin) || run.outcome !== null || frame.sequence !== run.sequence + 1) {
    run.error = WORKER_COPY.invalid
    return false
  }
  run.sequence = frame.sequence
  const update = frame.update
  if (update.kind === 'finished') run.outcome = update.outcome
  else if (update.kind === 'truncated' || update.kind === 'frameLimitExceeded') run.truncated = true
  else {
    const bytes = workerBytes(update.text)
    run.logs.push({ sequence: frame.sequence, stream: update.stream, text: update.text, bytes })
    run.bytes += bytes
    while (run.logs.length > WORKER_LIMITS.logRecords || run.bytes > WORKER_LIMITS.logBytes) {
      const removed = run.logs.shift()
      if (removed === undefined) throw new Error(WORKER_COPY.invalid)
      run.bytes -= removed.bytes
      run.truncated = true
    }
  }
  return true
}
function connected(endpoint: string) {
  const connection = useRemoteConnectionsStore().recordFor(endpoint)
  return connection !== null && (connection.health.status === 'connected' || connection.health.status === 'invalidated')
    ? connection : null
}
function cancelLiveStaging(endpoint: string): void {
  const record = useRemoteConnectionsStore().recordFor(endpoint)
  if (record === null) {
    useMessagesStore().add({ key: `remote-worker:staging-job-missing:${endpoint}`, severity: 'error',
      source: REMOTE_CONNECT_COPY.stagingResources, text: REMOTE_CONNECT_COPY.stagingJobMissing })
    return
  }
  cancelResourceStaging(record.stagingJob)
}
export const useRemoteWorkersStore = defineStore('remoteWorkers', {
  state: () => ({
    ready: false, generation: 0, connectionError: null as string | null,
    profiles: {} as Record<string, ProfileState>, pending: {} as Record<string, PendingLaunch>,
    runs: {} as Record<string, WorkerRun>,
    consentRequired: {} as Record<string, boolean>, bundleUnavailable: {} as Record<string, boolean>,
    taskIds: {} as Record<string, BackgroundTaskId>,
  }),
  actions: {
    reportUnreadableRemoteConsentGrants(count: number): void {
      const key = REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY.unreadable(count)
      const messages = useMessagesStore()
      if (messages.items.some(item => item.key === key)) return
      messages.add({ key, severity: 'warning', source: REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.loading,
        text: REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.unreadable(count) })
    },
    reportRemoteConsentGrantRevocationFailure(identity: string, message: string): void {
      useMessagesStore().add({ key: REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY.revoke(identity), severity: 'error',
        source: REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.revoke, text: message })
    },
    reportRemoteConsentGrantReadFailure(error: IpcError, retry: () => Promise<void>): void {
      useMessagesStore().add({ key: REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY.read, severity: 'error',
        failure: { kind: 'remote-consent-grants', code: error.code },
        source: REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.loading, text: error.message,
        action: isSchedulerSaturated(error)
          ? { label: REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.retry, run: retry } : undefined })
    },
    async readRemoteConsentGrants(current: () => boolean, retry: () => Promise<void>) {
      try {
        const result = await retryTransientRead(() => current() ? commands.listRemoteDeploymentConsent()
          : Promise.resolve({ status: 'error' as const,
            error: { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.loading } }))
        if (current() && result.status === 'error' && !isNonFailureOperation(result.error)
          && (!isTransientBusy(result.error) || isSchedulerSaturated(result.error))) {
          this.reportRemoteConsentGrantReadFailure(result.error, retry)
        } else if (current() && result.status === 'ok') {
          const messages = useMessagesStore()
          for (const message of messages.items) {
            if (message.key.startsWith(REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY.unreadablePrefix)) messages.dismiss(message.id)
          }
          if (result.data.unreadableCount > 0) this.reportUnreadableRemoteConsentGrants(result.data.unreadableCount)
          messages.dismissKey(REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY.read)
        }
        return result
      } catch (reason: unknown) {
        const error = worktreeError(reason)
        if (current() && !isNonFailureOperation(error)
          && (!isTransientBusy(error) || isSchedulerSaturated(error))) this.reportRemoteConsentGrantReadFailure(error, retry)
        return { status: 'error', error } as const
      }
    },
    async revokeRemoteConsentGrant(target: RemoteDeploymentTarget, identity: string) {
      try {
        const result = await commands.revokeRemoteDeploymentConsent(target)
        if (result.status === 'error' && !isNonFailureOperation(result.error)
          && !isTransientBusy(result.error)) this.reportRemoteConsentGrantRevocationFailure(identity, result.error.message)
        else if (result.status === 'ok' && !result.data) useMessagesStore().add({ key: REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY.stale(identity),
          severity: 'warning', source: REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.loading,
          text: REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY.staleNotice })
        else if (result.status === 'ok') useMessagesStore().dismissKey(REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY.revoke(identity))
        return result
      } catch (reason: unknown) {
        const error = worktreeError(reason)
        if (!isNonFailureOperation(error) && !isTransientBusy(error)) this.reportRemoteConsentGrantRevocationFailure(identity, error.message)
        return { status: 'error', error } as const
      }
    },
    reportConsentBundleFailure(identityKey: string): void {
      useMessagesStore().add({ key: REMOTE_CONSENT_MESSAGE_IDENTITY.bundle(identityKey), severity: 'error',
        source: REMOTE_CONSENT_COPY.title, text: REMOTE_CONSENT_COPY.containedFailedVerification })
    },
    reportConsentGrantFailure(identityKey: string, message: string): void {
      useMessagesStore().add({ key: REMOTE_CONSENT_MESSAGE_IDENTITY.grant(identityKey), severity: 'error',
        source: REMOTE_CONSENT_COPY.title, text: message })
    },
    subscriptionReady(): void { this.ready = true; this.connectionError = null },
    reportLaunchFailure(endpoint: string, message: string): void {
      useMessagesStore().add({ key: `remote-worker:launch:${endpoint}`, severity: 'error',
        source: WORKER_COPY.heading, text: message })
    },
    reportStagingFailure(endpoint: string, message: string): void {
      const host = useRemoteConnectionsStore().recordFor(endpoint)?.host ?? endpoint
      useBackgroundTasksStore().recordFailure({ kind: 'remote-resource-staging', repoPath: null,
        subject: REMOTE_CONNECT_COPY.stagingResources, identityKey: host }, message, null)
    },
    finishTask(endpoint: string, run: WorkerRun): void {
      const id = this.taskIds[endpoint]
      if (id === undefined) return
      const tasks = useBackgroundTasksStore()
      if (run.error !== null) tasks.fail(id, run.error, null)
      else if (run.outcome !== null) {
        if (run.outcome.kind === 'exited' && run.outcome.code === WORKER_SUCCESS_EXIT_CODE) tasks.settle(id)
        else tasks.fail(id, workerOutcomeLabel(run.outcome), null)
      } else return
      delete this.taskIds[endpoint]
    },
    abandonTask(endpoint: string): void {
      const id = this.taskIds[endpoint]
      if (id === undefined) return
      useBackgroundTasksStore().abandon(id)
      delete this.taskIds[endpoint]
    },
    retire(message: string = WORKER_COPY.interrupted): void {
      for (const endpoint of Object.keys(this.taskIds)) this.abandonTask(endpoint)
      this.ready = false
      this.generation += 1
      this.connectionError = message
      this.pending = {}
      this.profiles = {}
      this.runs = {}
      this.consentRequired = {}
      this.bundleUnavailable = {}
    },
    retireEndpoint(endpoint: string): void {
      this.abandonTask(endpoint)
      delete this.pending[endpoint]
      delete this.profiles[endpoint]
      delete this.runs[endpoint]
      delete this.consentRequired[endpoint]
      delete this.bundleUnavailable[endpoint]
    },
    async loadProfiles(endpoint: string): Promise<void> {
      const connection = connected(endpoint)
      if (connection === null) return
      if (Object.keys(this.profiles).length >= WORKER_LIMITS.runs && this.profiles[endpoint] === undefined) {
        this.connectionError = WORKER_COPY.capacity
        useMessagesStore().add({ key: `remote-worker:profiles:${endpoint}`, severity: 'error',
          source: WORKER_COPY.loading, text: WORKER_COPY.capacity })
        return
      }
      this.profiles[endpoint] = { sessionId: connection.sessionId, incarnation: connection.incarnation, profiles: [], loading: true, error: null }
      const state = this.profiles[endpoint]!
      const generation = this.generation
      const current = () => generation === this.generation && this.profiles[endpoint] === state
        && connected(endpoint)?.sessionId === state.sessionId && connected(endpoint)?.incarnation === state.incarnation
      try {
        const result = await commands.listRemoteWorkerProfiles(endpoint)
        if (!current()) return
        if (result.status === 'error') state.error = result.error.message
        else if (!isWorkerProfiles(result.data)) state.error = WORKER_COPY.invalid
        else state.profiles = result.data
        if (state.error !== null) useMessagesStore().add({ key: `remote-worker:profiles:${endpoint}`,
          severity: 'error', source: WORKER_COPY.loading, text: state.error })
        else useMessagesStore().dismissKey(`remote-worker:profiles:${endpoint}`)
      } catch {
        if (current()) {
          state.error = WORKER_COPY.failed
          useMessagesStore().add({ key: `remote-worker:profiles:${endpoint}`, severity: 'error',
            source: WORKER_COPY.loading, text: WORKER_COPY.failed })
        }
      }
      finally { if (current()) state.loading = false }
    },
    refreshLeases(endpoint: string): void {
      const repository = useRepositoryStore()
      const ids = new Set(Object.keys(repository.tabStates))
      if (repository.activeTabId !== null) ids.add(repository.activeTabId)
      for (const id of ids) {
        if (repository.resolveTab(id)?.state.repoPath === endpoint) void repository.loadAgentWorktreeLeases(id)
      }
    },
    receive(payload: unknown): boolean {
      if (!this.ready || !isWorkerOutput(payload)) return false
      const connection = connected(payload.origin.endpoint)
      if (connection === null || connection.sessionId !== payload.origin.sessionId || connection.incarnation !== payload.origin.incarnation) return false
      const endpoint = payload.origin.endpoint
      let resolvedRun = this.runs[endpoint]
      if (resolvedRun === undefined || resolvedRun.leaseId !== payload.leaseId) {
        const pending = this.pending[endpoint]
        if (pending === undefined || pending.generation !== this.generation
          || pending.sessionId !== payload.origin.sessionId || pending.incarnation !== payload.origin.incarnation) return false
        resolvedRun = pending.early[payload.leaseId]
        if (resolvedRun === undefined) {
          if (Object.keys(pending.early).length >= WORKER_LIMITS.earlyLeases) {
            this.reportLaunchFailure(endpoint, WORKER_COPY.capacity)
            return false
          }
          const constructedRun = runFor(payload)
          pending.early[payload.leaseId] = constructedRun
          const insertedRun = pending.early[payload.leaseId]
          if (insertedRun === undefined) throw new Error(WORKER_COPY.earlyRunInsertMissing)
          resolvedRun = insertedRun
        }
      }
      if (!sameWorkerOrigin(resolvedRun.origin, payload.origin)) return false
      const accepted = apply(resolvedRun, payload)
      if (this.runs[endpoint] === resolvedRun) this.finishTask(endpoint, resolvedRun)
      if (accepted && payload.update.kind === 'finished') this.refreshLeases(endpoint)
      return accepted
    },
    async launch(endpoint: string, worktreePath: string, profileId: string, input: string): Promise<boolean> {
      if (!this.ready || this.pending[endpoint] !== undefined) return false
      const connection = connected(endpoint)
      const profiles = this.profiles[endpoint]
      if (connection === null || profiles === undefined || profiles.loading || profiles.error !== null
        || profiles.sessionId !== connection.sessionId || profiles.incarnation !== connection.incarnation
        || !profiles.profiles.some(profile => profile.profileId === profileId)) return false
      this.consentRequired[endpoint] = false
      this.bundleUnavailable[endpoint] = false
      if (!input.trim() || workerBytes(input) > WORKER_LIMITS.inputBytes) {
        this.reportLaunchFailure(endpoint, WORKER_COPY.inputInvalid)
        return false
      }
      if (Object.keys(this.runs).length >= WORKER_LIMITS.runs && this.runs[endpoint] === undefined) {
        this.reportLaunchFailure(endpoint, WORKER_COPY.capacity)
        return false
      }
      this.pending[endpoint] = { sessionId: connection.sessionId, incarnation: connection.incarnation, generation: this.generation, early: {} }
      const pending = this.pending[endpoint]!
      const current = () => this.pending[endpoint] === pending && pending.generation === this.generation
        && connected(endpoint)?.sessionId === pending.sessionId && connected(endpoint)?.incarnation === pending.incarnation
      let provisioning: BackgroundTaskId | null = null
      let starting: BackgroundTaskId | null = null
      try {
        const repository = useRepositoryStore()
        const tabId = repository.activeTabId
        await repository.loadAgentWorktreeLeases(tabId)
        if (!current()) return false
        const tab = repository.resolveTab(tabId)
        if (tab === null || tab.state.repoPath !== endpoint || tab.state.agentWorktreeLeasesUnavailable
          || !tab.state.worktreeRows.some(row => row.worktree.path === worktreePath && row.state?.isCurrent === true)
          || tab.state.agentWorktreeLeases.some(lease => lease.worktreePath === worktreePath)) {
          this.reportLaunchFailure(endpoint, WORKER_COPY.busy)
          return false
        }
        const taskId = crypto.randomUUID()
        const tasks = useBackgroundTasksStore()
        provisioning = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
          kind: 'component-progress', repoPath: worktreePath, subject: WORKER_COPY.provisioning, identityKey: endpoint,
          cancel: () => cancelLiveStaging(endpoint) })
        const provisioned = await commands.provisionRemoteWorkerResources(endpoint)
        if (!current()) {
          tasks.abandon(provisioning)
          provisioning = null
          return false
        }
        if (provisioned.status === 'error') {
          const code = provisioned.error.remoteConnect?.code
          if (code === 'cancelled') {
            tasks.abandon(provisioning)
            provisioning = null
            return false
          }
          if (code === 'consentMissing' || code === 'consentArtifactUnapproved') {
            tasks.abandon(provisioning)
            provisioning = null
            this.consentRequired[endpoint] = true
            return false
          }
          if (code === 'resourceBundleUnavailable') {
            tasks.abandon(provisioning)
            provisioning = null
            this.bundleUnavailable[endpoint] = true
            return false
          }
          tasks.fail(provisioning, provisioned.error.message, null, false)
          provisioning = null
          if (code === 'resourceBundleFailedVerification') {
            const live = useRemoteConnectionsStore().recordFor(endpoint)
            if (live !== null) live.resourceBundleStatus = 'failedVerification'
            useMessagesStore().add({ key: `remote-worker:bundle:${endpoint}`, severity: 'error',
              source: WORKER_COPY.heading, text: provisioned.error.message })
            return false
          }
          this.reportStagingFailure(endpoint, provisioned.error.message)
          return false
        }
        if (provisioned.data === 'missing') {
          tasks.abandon(provisioning)
          provisioning = null
          this.bundleUnavailable[endpoint] = true
          return false
        }
        if (provisioned.data !== 'available') {
          const message = provisioned.data === 'failedVerification'
            ? WORKER_COPY.bundleFailedVerification : WORKER_COPY.invalid
          tasks.fail(provisioning, message, null, false)
          provisioning = null
          if (provisioned.data === 'failedVerification') {
            const live = useRemoteConnectionsStore().recordFor(endpoint)
            if (live !== null) live.resourceBundleStatus = 'failedVerification'
          }
          useMessagesStore().add({ key: `remote-worker:bundle:${endpoint}`, severity: 'error',
            source: WORKER_COPY.heading, text: message })
          return false
        }
        tasks.settle(provisioning)
        provisioning = null
        useMessagesStore().dismissKey(`remote-worker:bundle:${endpoint}`)
        const live = useRemoteConnectionsStore().recordFor(endpoint)
        if (live !== null) live.resourceBundleStatus = 'available'
        starting = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
          kind: 'component-progress', repoPath: worktreePath, subject: WORKER_COPY.starting, identityKey: endpoint })
        const result = await commands.launchRemoteWorker(endpoint, profileId, taskId, input)
        if (!current()) {
          tasks.abandon(starting)
          starting = null
          return false
        }
        if (result.status === 'error') {
          tasks.fail(starting, result.error.message, null, false)
          starting = null
          this.reportLaunchFailure(endpoint, result.error.message)
          return false
        }
        const value = result.data
        if (!isWorkerLaunch(value) || value.origin.endpoint !== endpoint || value.origin.sessionId !== pending.sessionId
          || value.origin.incarnation !== pending.incarnation || value.taskId !== taskId || value.profileId !== profileId) {
          tasks.fail(starting, WORKER_COPY.invalid, null, false)
          starting = null
          this.reportLaunchFailure(endpoint, WORKER_COPY.invalid)
          return false
        }
        const early = pending.early[value.leaseId]
        if (early !== undefined && !sameWorkerOrigin(early.origin, value.origin)) {
          tasks.fail(starting, WORKER_COPY.invalid, null, false)
          starting = null
          this.reportLaunchFailure(endpoint, WORKER_COPY.invalid)
          return false
        }
        tasks.settle(starting)
        starting = null
        const run = early ?? { origin: value.origin, leaseId: value.leaseId, sequence: 0, logs: [], bytes: 0, truncated: false, outcome: null, error: null }
        this.runs[endpoint] = run
        const insertedRun = this.runs[endpoint]
        if (insertedRun === undefined) throw new Error(WORKER_COPY.invalid)
        this.abandonTask(endpoint)
        this.taskIds[endpoint] = useBackgroundTasksStore().begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'component-progress', repoPath: worktreePath,
          subject: WORKER_COPY.running, identityKey: endpoint })
        this.finishTask(endpoint, insertedRun)
        this.refreshLeases(endpoint)
        useMessagesStore().dismissKey(`remote-worker:launch:${endpoint}`)
        return true
      } catch {
        if (provisioning !== null) {
          if (current()) useBackgroundTasksStore().fail(provisioning, WORKER_COPY.failed, null, false)
          else useBackgroundTasksStore().abandon(provisioning)
        }
        if (starting !== null) {
          if (current()) useBackgroundTasksStore().fail(starting, WORKER_COPY.failed, null, false)
          else useBackgroundTasksStore().abandon(starting)
        }
        if (current()) {
          this.reportLaunchFailure(endpoint, WORKER_COPY.failed)
        }
        return false
      }
      finally { if (this.pending[endpoint] === pending) delete this.pending[endpoint] }
    },
  },
})
