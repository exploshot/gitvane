import { defineStore } from 'pinia'

import { toIpcError } from '@/utils/ipcError'
import { applyCloneUpdate, buildCloneRequest, publishCloneCancellationError, registerCloneBackgroundTask, TERMINAL_STATUSES, updateCloneBackgroundTask } from '@/stores/cloneShared'
import { LOCAL_CLONE_COPY, LOCAL_CLONE_FAILURE_COPY, LOCAL_CLONE_TASK_SCOPE } from '@/constants/localClone'
import { commands } from '@/api/ipcCommands'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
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
  backgroundTaskIds: Record<string, number>
  pendingEvents: Record<string, LocalCloneProgressEvent[]>
  starting: boolean
  cancelling: Record<string, boolean>
  startError: IpcError | null
  cancelErrors: Record<string, IpcError>
  listenerError: string | null
}

export const useLocalCloneStore = defineStore('localClone', {
  state: (): LocalCloneState => (
    { jobs: {}, backgroundTaskIds: {}, pendingEvents: {}, starting: false, cancelling: {}, startError: null, cancelErrors: {}, listenerError: null }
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
    async startClone(draft: LocalCloneDraft): Promise<string | null> {
      this.startError = null
      if (this.starting) return null
      this.starting = true
      try {
        const result = await commands.startLocalClone(buildCloneRequest(draft))
        if (result.status === 'error') {
          this.startError = result.error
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
        const taskId = registerCloneBackgroundTask(insertedJob, LOCAL_CLONE_TASK_SCOPE, () => {
          void this.cancelClone(jobId).then(accepted => {
            const activeTaskId = this.backgroundTaskIds[jobId]
            if (activeTaskId !== undefined) useBackgroundTasksStore().setCancelling(activeTaskId, accepted)
          })
        })
        this.backgroundTaskIds[jobId] = taskId
        const activeTaskId = this.backgroundTaskIds[jobId]
        if (activeTaskId === undefined) throw new Error(LOCAL_CLONE_COPY.backgroundTaskInsertMissing)
        const buffered = this.pendingEvents[jobId]
        if (buffered !== undefined) {
          delete this.pendingEvents[jobId]
          for (const bufferedEvent of buffered) {
            if (TERMINAL_STATUSES.includes(insertedJob.status)) break
            applyCloneUpdate(insertedJob, bufferedEvent.update)
          }
          updateCloneBackgroundTask(activeTaskId, insertedJob, LOCAL_CLONE_FAILURE_COPY)
          if (TERMINAL_STATUSES.includes(insertedJob.status)) delete this.backgroundTaskIds[jobId]
          if (TERMINAL_STATUSES.includes(insertedJob.status)) {
            if (insertedJob.status === 'succeeded') useRecentRepositories().recordRepository(insertedJob.destination)
            this.pruneTerminalJobs()
          }
        }
        return jobId
      } catch (reason: unknown) {
        this.startError = toIpcError(reason, String(reason))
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
        if (result.status === 'error') {
          this.cancelErrors[jobId] = result.error
          publishCloneCancellationError('local', jobId, result.error.message)
          return false
        }
        if (!result.data.accepted) {
          this.cancelErrors[jobId] = { code: 'ipc', message: LOCAL_CLONE_COPY.cancelRefused }
          publishCloneCancellationError('local', jobId, LOCAL_CLONE_COPY.cancelRefused)
          return false
        }
        if (!TERMINAL_STATUSES.includes(job.status)) job.status = 'cancelling'
        return true
      } catch (reason: unknown) {
        const error = toIpcError(reason, LOCAL_CLONE_COPY.cancelRefused)
        this.cancelErrors[jobId] = error
        publishCloneCancellationError('local', jobId, error.message)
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
      const taskId = this.backgroundTaskIds[event.jobId]
      if (taskId !== undefined) {
        updateCloneBackgroundTask(taskId, job, LOCAL_CLONE_FAILURE_COPY)
        if (TERMINAL_STATUSES.includes(job.status)) delete this.backgroundTaskIds[event.jobId]
      }
      if (TERMINAL_STATUSES.includes(job.status)) {
        if (job.status === 'succeeded') useRecentRepositories().recordRepository(job.destination)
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
