import { defineStore } from 'pinia'

import { applyCloneUpdate, buildCloneRequest, cancelCloneJob, cloneBackgroundTasksFor, registerCloneBackgroundTask, TERMINAL_STATUSES, updateCloneBackgroundTask } from '@/stores/cloneShared'
import { toIpcError } from '@/utils/ipcError'
import { CLONE_MODAL_COPY, CLONE_REMOTE_CONNECT_RETURN_INTENT } from '@/constants/clone'
import { REMOTE_CLONE_COPY, REMOTE_CLONE_FAILURE_COPY, REMOTE_CLONE_LISTENER_TASK_KEY, remoteCloneErrorMessage } from '@/constants/remoteClone'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import type { CloneFailure, CloneProgressFrame, CloneStage, IpcError } from '@/types/generated/bindings'

export type CloneJobStatus = 'starting' | 'running' | 'cancelling' | 'succeeded' | 'cancelled' | 'failed'
export const MAX_PENDING_REMOTE_FRAMES_PER_JOB = 16
export const MAX_PENDING_REMOTE_JOB_IDS = 8
export const MAX_RETAINED_TERMINAL_REMOTE_JOBS = 32

// see NGG-335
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
  remoteConnectReturnIntent: string | null
}

export const useRemoteCloneStore = defineStore('remoteClone', {
  state: (): RemoteCloneState => ({ jobs: {}, backgroundTaskIds: {}, pendingFrames: {}, pendingSessionId: null, pendingIncarnation: null, starting: false, cancelling: {}, remoteConnectReturnIntent: null }),
  getters: {
    jobFor(state) {
      return (jobId: string): CloneJobRecord | null => state.jobs[jobId] ?? null
    },
  },
  actions: {
    reportStartFailure(error: IpcError, sessionId: string, incarnation: string, draft: CloneDraft): void {
      useMessagesStore().add({ key: JSON.stringify(['clone:remote-start', sessionId, incarnation, draft.url, draft.destination]), severity: 'error', source: CLONE_MODAL_COPY.title,
        text: remoteCloneErrorMessage(error.remoteClone?.code, error.message) })
    },
    reportListenerFailure(): void {
      const tasks = cloneBackgroundTasksFor(this)
      const taskId = tasks.begin({ kind: 'component-progress', phase: 'running',
        subject: REMOTE_CLONE_COPY.progressListener, identityKey: REMOTE_CLONE_LISTENER_TASK_KEY })
      tasks.finishClone(taskId, 'failed', REMOTE_CLONE_COPY.notificationsUnavailable)
    },
    requestRemoteConnectReturn(): void {
      this.remoteConnectReturnIntent = CLONE_REMOTE_CONNECT_RETURN_INTENT
    },
    consumeRemoteConnectReturn(): boolean {
      const pending = this.remoteConnectReturnIntent === CLONE_REMOTE_CONNECT_RETURN_INTENT
      this.remoteConnectReturnIntent = null
      return pending
    },
    async startClone(sessionId: string, incarnation: string, draft: CloneDraft): Promise<string | null> {
      if (this.starting) return null
      const tasks = cloneBackgroundTasksFor(this)
      this.pendingSessionId = sessionId
      this.pendingIncarnation = incarnation
      this.starting = true
      try {
        const result = await commands.startRemoteClone(sessionId, incarnation, buildCloneRequest(draft))
        if (result.status === 'error') {
          this.reportStartFailure(result.error, sessionId, incarnation, draft)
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
        useMessagesStore().dismissKey(JSON.stringify(['clone:remote-start', sessionId, incarnation, draft.url, draft.destination]))
        const taskId = registerCloneBackgroundTask(tasks, insertedJob, `remote:${sessionId}:${incarnation}`, () => {
          void this.cancelClone(jobId).then(accepted => {
            const activeTaskId = this.backgroundTaskIds[jobId]
            if (activeTaskId !== undefined) tasks.setCancelling(activeTaskId, accepted)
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
        this.reportStartFailure(toIpcError(reason, String(reason)), sessionId, incarnation, draft)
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
      const identity = job === undefined ? null : { sessionId: job.sessionId, incarnation: job.incarnation }
      return cancelCloneJob({
        jobId, job, cancelling: this.cancelling,
        scope: 'remote', failureLabel: REMOTE_CLONE_COPY.cancelFailed,
        call: candidate => commands.cancelRemoteClone(candidate.sessionId, candidate.incarnation, jobId),
        isCurrent: candidate => this.jobs[jobId] === candidate
          && candidate.sessionId === identity?.sessionId
          && candidate.incarnation === identity?.incarnation
          && !TERMINAL_STATUSES.includes(candidate.status),
      })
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
        updateCloneBackgroundTask(cloneBackgroundTasksFor(this), taskId, job, REMOTE_CLONE_FAILURE_COPY)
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
        }
      }
    },
  },
})
