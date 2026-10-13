import { defineStore } from 'pinia'

import { applyCloneUpdate, buildCloneRequest, publishCloneCancellationError, registerCloneBackgroundTask, TERMINAL_STATUSES, updateCloneBackgroundTask } from '@/stores/cloneShared'
import { toIpcError } from '@/utils/ipcError'
import { CLONE_REMOTE_CONNECT_RETURN_INTENT } from '@/constants/clone'
import { REMOTE_CLONE_COPY, REMOTE_CLONE_FAILURE_COPY } from '@/constants/remoteClone'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { commands } from '@/api/ipcCommands'
import type { CloneFailure, CloneProgressFrame, CloneStage, IpcError } from '@/types/generated/bindings'

export type CloneJobStatus = 'starting' | 'running' | 'cancelling' | 'succeeded' | 'cancelled' | 'failed'
export const MAX_PENDING_REMOTE_FRAMES_PER_JOB = 16
export const MAX_PENDING_REMOTE_JOB_IDS = 8
export const MAX_RETAINED_TERMINAL_REMOTE_JOBS = 32

// see NGG-335: fields shared by local and remote clone job records.
export interface CloneProgressJob {
  jobId: string
  url: string
  destination: string
  status: CloneJobStatus
  stage: CloneStage | null
  completedUnits: number
  totalUnits: number | null
  failure: CloneFailure | null
  failureDetail: string | null
}

export interface CloneJobRecord extends CloneProgressJob {
  sessionId: string
  incarnation: string
  headOid: string | null
  lastSequence: number
}

export interface CloneDraft {
  url: string
  destination: string
}

interface RemoteCloneState {
  jobs: Record<string, CloneJobRecord>
  backgroundTaskIds: Record<string, number>
  pendingFrames: Record<string, CloneProgressFrame[]>
  pendingSessionId: string | null
  pendingIncarnation: string | null
  starting: boolean
  cancelling: Record<string, boolean>
  startError: IpcError | null
  cancelErrors: Record<string, IpcError>
  remoteConnectReturnIntent: string | null
}

export const useRemoteCloneStore = defineStore('remoteClone', {
  state: (): RemoteCloneState => ({ jobs: {}, backgroundTaskIds: {}, pendingFrames: {}, pendingSessionId: null, pendingIncarnation: null, starting: false, cancelling: {}, startError: null, cancelErrors: {}, remoteConnectReturnIntent: null }),
  getters: {
    jobFor(state) {
      return (jobId: string): CloneJobRecord | null => state.jobs[jobId] ?? null
    },
    cancelErrorFor(state) {
      return (jobId: string): IpcError | null => state.cancelErrors[jobId] ?? null
    },
  },
  actions: {
    requestRemoteConnectReturn(): void {
      this.remoteConnectReturnIntent = CLONE_REMOTE_CONNECT_RETURN_INTENT
    },
    consumeRemoteConnectReturn(): boolean {
      const pending = this.remoteConnectReturnIntent === CLONE_REMOTE_CONNECT_RETURN_INTENT
      this.remoteConnectReturnIntent = null
      return pending
    },
    async startClone(sessionId: string, incarnation: string, draft: CloneDraft): Promise<string | null> {
      this.startError = null
      if (this.starting) return null
      this.pendingSessionId = sessionId
      this.pendingIncarnation = incarnation
      this.starting = true
      try {
        const result = await commands.startRemoteClone(sessionId, incarnation, buildCloneRequest(draft))
        if (result.status === 'error') {
          this.startError = result.error
          return null
        }
        const jobId = result.data.jobId
        this.jobs[jobId] = {
          jobId, sessionId, incarnation, url: draft.url, destination: result.data.destination,
          status: 'starting', stage: null, completedUnits: 0, totalUnits: null,
          headOid: null, failure: null, failureDetail: null, lastSequence: 0,
        }
        const insertedJob = this.jobs[jobId]
        if (insertedJob === undefined) throw new Error(REMOTE_CLONE_COPY.jobInsertMissing)
        const taskId = registerCloneBackgroundTask(insertedJob, `remote:${sessionId}:${incarnation}`, () => {
          void this.cancelClone(jobId).then(accepted => {
            const activeTaskId = this.backgroundTaskIds[jobId]
            if (activeTaskId !== undefined) useBackgroundTasksStore().setCancelling(activeTaskId, accepted)
          })
        })
        this.backgroundTaskIds[jobId] = taskId
        const buffered = this.pendingFrames[jobId]
        if (buffered !== undefined) {
          for (const bufferedFrame of buffered) {
            if (bufferedFrame.sessionId === sessionId && bufferedFrame.incarnation === incarnation) {
              this.applyProgressFrame(bufferedFrame)
            }
          }
        }
        return jobId
      } catch (reason: unknown) {
        this.startError = toIpcError(reason, String(reason))
        return null
      } finally {
        this.pendingFrames = {}
        this.pendingSessionId = null
        this.pendingIncarnation = null
        this.starting = false
      }
    },
    async cancelClone(jobId: string): Promise<boolean> {
      const job = this.jobs[jobId]
      if (job === undefined || TERMINAL_STATUSES.includes(job.status) || this.cancelling[jobId] === true) return false
      delete this.cancelErrors[jobId]
      this.cancelling[jobId] = true
      try {
        const result = await commands.cancelRemoteClone(job.sessionId, job.incarnation, jobId)
        if (result.status === 'error') {
          if (this.jobs[jobId] === job) {
            this.cancelErrors[jobId] = result.error
            publishCloneCancellationError('remote', jobId, result.error.message)
          }
          return false
        }
        if (!result.data.accepted) {
          if (this.jobs[jobId] === job) {
            this.cancelErrors[jobId] = { code: 'ipc', message: REMOTE_CLONE_COPY.cancelFailed }
            publishCloneCancellationError('remote', jobId, REMOTE_CLONE_COPY.cancelFailed)
          }
          return false
        }
        if (!TERMINAL_STATUSES.includes(job.status)) job.status = 'cancelling'
        return true
      } catch (reason: unknown) {
        if (this.jobs[jobId] === job) {
          const error = toIpcError(reason, REMOTE_CLONE_COPY.cancelFailed)
          this.cancelErrors[jobId] = error
          publishCloneCancellationError('remote', jobId, error.message)
        }
        return false
      } finally {
        delete this.cancelling[jobId]
      }
    },
    applyProgressFrame(frame: CloneProgressFrame): void {
      const job = this.jobs[frame.jobId]
      if (job === undefined) {
        if (!this.starting || frame.sessionId !== this.pendingSessionId || frame.incarnation !== this.pendingIncarnation) return
        const buffered = this.pendingFrames[frame.jobId]
        if (buffered === undefined && Object.keys(this.pendingFrames).length >= MAX_PENDING_REMOTE_JOB_IDS) return
        const frames = buffered ?? []
        if (frames.length >= MAX_PENDING_REMOTE_FRAMES_PER_JOB) frames.shift()
        frames.push(frame)
        this.pendingFrames[frame.jobId] = frames
        return
      }
      if (job.sessionId !== frame.sessionId || job.incarnation !== frame.incarnation) return
      if (TERMINAL_STATUSES.includes(job.status)) return
      const sequence = Number(frame.sequence)
      if (!Number.isSafeInteger(sequence) || sequence <= job.lastSequence) return
      job.lastSequence = sequence
      applyCloneUpdate(job, frame.update)
      const taskId = this.backgroundTaskIds[frame.jobId]
      if (taskId !== undefined) {
        updateCloneBackgroundTask(taskId, job, REMOTE_CLONE_FAILURE_COPY)
        if (TERMINAL_STATUSES.includes(job.status)) delete this.backgroundTaskIds[frame.jobId]
      }
      if (TERMINAL_STATUSES.includes(job.status)) {
        delete this.jobs[job.jobId]
        this.jobs[job.jobId] = job
        this.pruneTerminalJobs()
      }
    },
    pruneTerminalJobs(): void {
      const terminalJobIds = Object.values(this.jobs)
        .filter(candidate => TERMINAL_STATUSES.includes(candidate.status))
        .map(candidate => candidate.jobId)
      while (terminalJobIds.length > MAX_RETAINED_TERMINAL_REMOTE_JOBS) {
        const oldestJobId = terminalJobIds.shift()
        if (oldestJobId !== undefined) {
          delete this.jobs[oldestJobId]
          delete this.cancelErrors[oldestJobId]
        }
      }
    },
  },
})
