import { defineStore } from 'pinia'
import { WORKER_COPY, WORKER_LIMITS } from '@/constants/remoteWorkers'
import { isWorkerLaunch, isWorkerOutput, isWorkerProfiles, sameWorkerOrigin, workerBytes } from '@/composables/remoteWorkerEvents'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/types/generated/bindings'
import type { RemoteWorkerOrigin, RemoteWorkerOutcome, RemoteWorkerOutputEvent, RemoteWorkerProfile } from '@/types/generated/bindings'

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
export const useRemoteWorkersStore = defineStore('remoteWorkers', {
  state: () => ({
    ready: false, generation: 0, connectionError: null as string | null,
    profiles: {} as Record<string, ProfileState>, pending: {} as Record<string, PendingLaunch>,
    runs: {} as Record<string, WorkerRun>, launchErrors: {} as Record<string, string | null>,
  }),
  actions: {
    subscriptionReady(): void { this.ready = true; this.connectionError = null },
    retire(message: string = WORKER_COPY.interrupted): void {
      this.ready = false
      this.generation += 1
      this.connectionError = message
      this.pending = {}
      this.profiles = {}
      this.runs = {}
      this.launchErrors = {}
    },
    retireEndpoint(endpoint: string): void {
      delete this.pending[endpoint]
      delete this.profiles[endpoint]
      delete this.runs[endpoint]
      delete this.launchErrors[endpoint]
    },
    async loadProfiles(endpoint: string): Promise<void> {
      const connection = connected(endpoint)
      if (connection === null) return
      if (Object.keys(this.profiles).length >= WORKER_LIMITS.runs && this.profiles[endpoint] === undefined) {
        this.connectionError = WORKER_COPY.capacity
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
      } catch { if (current()) state.error = WORKER_COPY.failed }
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
            this.launchErrors[endpoint] = WORKER_COPY.capacity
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
      this.launchErrors[endpoint] = null
      if (!input.trim() || workerBytes(input) > WORKER_LIMITS.inputBytes) {
        this.launchErrors[endpoint] = WORKER_COPY.inputInvalid
        return false
      }
      if (Object.keys(this.runs).length >= WORKER_LIMITS.runs && this.runs[endpoint] === undefined) {
        this.launchErrors[endpoint] = WORKER_COPY.capacity
        return false
      }
      this.pending[endpoint] = { sessionId: connection.sessionId, incarnation: connection.incarnation, generation: this.generation, early: {} }
      const pending = this.pending[endpoint]!
      const current = () => this.pending[endpoint] === pending && pending.generation === this.generation
        && connected(endpoint)?.sessionId === pending.sessionId && connected(endpoint)?.incarnation === pending.incarnation
      try {
        const repository = useRepositoryStore()
        const tabId = repository.activeTabId
        await repository.loadAgentWorktreeLeases(tabId)
        if (!current()) return false
        const tab = repository.resolveTab(tabId)
        if (tab === null || tab.state.repoPath !== endpoint || tab.state.agentWorktreeLeasesUnavailable
          || !tab.state.worktreeRows.some(row => row.worktree.path === worktreePath && row.state?.isCurrent === true)
          || tab.state.agentWorktreeLeases.some(lease => lease.worktreePath === worktreePath)) {
          this.launchErrors[endpoint] = WORKER_COPY.busy
          return false
        }
        const taskId = crypto.randomUUID()
        const result = await commands.launchRemoteWorker(endpoint, profileId, taskId, input)
        if (!current()) return false
        if (result.status === 'error') { this.launchErrors[endpoint] = result.error.message; return false }
        const value = result.data
        if (!isWorkerLaunch(value) || value.origin.endpoint !== endpoint || value.origin.sessionId !== pending.sessionId
          || value.origin.incarnation !== pending.incarnation || value.taskId !== taskId || value.profileId !== profileId) {
          this.launchErrors[endpoint] = WORKER_COPY.invalid
          return false
        }
        const early = pending.early[value.leaseId]
        if (early !== undefined && !sameWorkerOrigin(early.origin, value.origin)) {
          this.launchErrors[endpoint] = WORKER_COPY.invalid
          return false
        }
        this.runs[endpoint] = early ?? { origin: value.origin, leaseId: value.leaseId, sequence: 0, logs: [], bytes: 0, truncated: false, outcome: null, error: null }
        this.refreshLeases(endpoint)
        return true
      } catch { if (current()) this.launchErrors[endpoint] = WORKER_COPY.failed; return false }
      finally { if (this.pending[endpoint] === pending) delete this.pending[endpoint] }
    },
  },
})
