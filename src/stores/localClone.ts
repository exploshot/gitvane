import { defineStore } from 'pinia'

import { toIpcError } from '@/utils/ipcError'
import { applyCloneUpdate, buildCloneRequest, TERMINAL_STATUSES } from '@/stores/cloneShared'
import { LOCAL_CLONE_COPY, LOCAL_CLONE_FAILURE_COPY } from '@/constants/localClone'
import { CLONE_MODAL_COPY } from '@/constants/clone'
import { REMOTE_CLONE_COPY, remoteCloneErrorMessage } from '@/constants/remoteClone'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import type { CloneProgressJob } from '@/stores/remoteClone'
import type { IpcError, LocalCloneProgressEvent } from '@/types/generated/bindings'

export const MAX_PENDING_EVENTS_PER_JOB = 16
export const MAX_PENDING_JOB_IDS = 8
export const MAX_RETAINED_TERMINAL_JOBS = 32

export interface LocalCloneJobRecord extends CloneProgressJob {
  headOid: string | null
}

export interface LocalCloneDraft {
  url: string
  destination: string
}

interface LocalCloneState {
  jobs: Record<string, LocalCloneJobRecord>
  pendingEvents: Record<string, LocalCloneProgressEvent[]>
  starting: boolean
  cancelling: Record<string, boolean>
  startError: IpcError | null
  cancelErrors: Record<string, IpcError>
  listenerError: string | null
}

export const useLocalCloneStore = defineStore('localClone', {
  state: (): LocalCloneState => (
    { jobs: {}, pendingEvents: {}, starting: false, cancelling: {}, startError: null, cancelErrors: {}, listenerError: null }
  ),
  getters: {
    jobFor(state) {
      return (jobId: string): LocalCloneJobRecord | null => state.jobs[jobId] ?? null
    },
    cancelErrorFor(state) {
      return (jobId: string): IpcError | null => state.cancelErrors[jobId] ?? null
    },
  },
  actions: {
    reportListenerFailure(message: string): void {
      this.listenerError = message
      useMessagesStore().add({ key: 'clone:local-listener', severity: 'error', source: CLONE_MODAL_COPY.title, text: message })
    },
    reportStartFailure(error: IpcError): void {
      this.startError = error
      useMessagesStore().add({ key: 'clone:local-start', severity: 'error', source: CLONE_MODAL_COPY.title,
        text: remoteCloneErrorMessage(error.remoteClone?.code, error.message) })
    },
    reportCancelFailure(jobId: string, error: IpcError): void {
      this.cancelErrors[jobId] = error
      useMessagesStore().add({ key: `clone:local:${jobId}:cancel`, severity: 'error',
        source: CLONE_MODAL_COPY.title, text: error.message })
    },
    reportJobFailure(job: LocalCloneJobRecord): void {
      useMessagesStore().add({ key: `clone:local:${job.jobId}`, severity: 'error', source: REMOTE_CLONE_COPY.failureSource,
        text: job.failure === null ? REMOTE_CLONE_COPY.startFailed : LOCAL_CLONE_FAILURE_COPY[job.failure],
        detail: job.failureDetail ?? undefined })
    },
    async startClone(draft: LocalCloneDraft): Promise<string | null> {
      this.startError = null
      if (this.starting) return null
      this.starting = true
      try {
        const result = await commands.startLocalClone(buildCloneRequest(draft))
        if (result.status === 'error') {
          this.reportStartFailure(result.error)
          return null
        }
        const jobId = result.data.jobId
        const job: LocalCloneJobRecord = {
          jobId, url: draft.url, destination: result.data.destination,
          status: 'starting', stage: null, completedUnits: 0, totalUnits: null,
          headOid: null, failure: null, failureDetail: null,
        }
        this.jobs[jobId] = job
        const insertedJob = this.jobs[jobId]
        if (insertedJob === undefined) throw new Error(LOCAL_CLONE_COPY.jobInsertMissing)
        const buffered = this.pendingEvents[jobId]
        if (buffered !== undefined) {
          delete this.pendingEvents[jobId]
          for (const bufferedEvent of buffered) {
            if (TERMINAL_STATUSES.includes(insertedJob.status)) break
            applyCloneUpdate(insertedJob, bufferedEvent.update)
          }
          if (TERMINAL_STATUSES.includes(insertedJob.status)) {
            if (insertedJob.status === 'succeeded') useRecentRepositories().recordRepository(insertedJob.destination)
            if (insertedJob.status === 'failed') this.reportJobFailure(insertedJob)
            this.pruneTerminalJobs()
          }
        }
        return jobId
      } catch (reason: unknown) {
        this.reportStartFailure(toIpcError(reason, String(reason)))
        return null
      } finally {
        this.pendingEvents = {}
        this.starting = false
      }
    },
    async cancelClone(jobId: string): Promise<boolean> {
      const job = this.jobs[jobId]
      if (job === undefined || TERMINAL_STATUSES.includes(job.status) || this.cancelling[jobId] === true) return false
      delete this.cancelErrors[jobId]
      this.cancelling[jobId] = true
      try {
        const result = await commands.cancelLocalClone(jobId)
        if (this.jobs[jobId] !== job || TERMINAL_STATUSES.includes(job.status)) return false
        if (result.status === 'error') { this.reportCancelFailure(jobId, result.error); return false }
        if (!result.data.accepted) {
          this.reportCancelFailure(jobId, { code: 'ipc', message: LOCAL_CLONE_COPY.cancelRefused })
          return false
        }
        if (!TERMINAL_STATUSES.includes(job.status)) job.status = 'cancelling'
        return true
      } catch (reason: unknown) {
        if (this.jobs[jobId] !== job || TERMINAL_STATUSES.includes(job.status)) return false
        this.reportCancelFailure(jobId, toIpcError(reason, LOCAL_CLONE_COPY.cancelRefused))
        return false
      } finally {
        delete this.cancelling[jobId]
      }
    },
    applyProgressEvent(event: LocalCloneProgressEvent): void {
      const job = this.jobs[event.jobId]
      if (job === undefined) {
        if (!this.starting) return
        const buffered = this.pendingEvents[event.jobId]
        if (buffered === undefined && Object.keys(this.pendingEvents).length >= MAX_PENDING_JOB_IDS) return
        if (buffered !== undefined && buffered.length >= MAX_PENDING_EVENTS_PER_JOB) return
        const events = buffered ?? []
        events.push(event)
        this.pendingEvents[event.jobId] = events
        return
      }
      if (TERMINAL_STATUSES.includes(job.status)) return
      applyCloneUpdate(job, event.update)
      if (TERMINAL_STATUSES.includes(job.status)) {
        if (job.status === 'succeeded') useRecentRepositories().recordRepository(job.destination)
        if (job.status === 'failed') this.reportJobFailure(job)
        this.pruneTerminalJobs()
      }
    },
    pruneTerminalJobs(): void {
      const terminalJobIds = Object.values(this.jobs)
        .filter(candidate => TERMINAL_STATUSES.includes(candidate.status))
        .map(candidate => candidate.jobId)
      while (terminalJobIds.length > MAX_RETAINED_TERMINAL_JOBS) {
        const oldestJobId = terminalJobIds.shift()
        if (oldestJobId !== undefined) delete this.jobs[oldestJobId]
      }
    },
  },
})
