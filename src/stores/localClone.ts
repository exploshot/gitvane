import { defineStore } from 'pinia'
import { isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'

import { errorMessage, toIpcError } from '@/utils/ipcError'
import { applyCloneUpdate, buildCloneRequest, cancelCloneJob, cloneBackgroundTasksFor, registerCloneBackgroundTask, TERMINAL_STATUSES, updateCloneBackgroundTask } from '@/stores/cloneShared'
import { LOCAL_CLONE_COPY, LOCAL_CLONE_FAILURE_COPY, LOCAL_CLONE_LISTENER_TASK_KEY, LOCAL_CLONE_TASK_SCOPE } from '@/constants/localClone'
import { CLONE_MODAL_COPY } from '@/constants/clone'
import { LOCAL_CLONE_PROGRESS_EVENT, remoteCloneErrorMessage } from '@/constants/remoteClone'
import { isLocalCloneProgressEvent } from '@/composables/remoteCloneEvents'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import { useRecentRepositories } from '@/stores/recentRepositories'
import type { CloneProgressJob } from '@/stores/remoteClone'
import type { IpcError, LocalCloneProgressEvent } from '@/types/generated/bindings'

export const MAX_PENDING_EVENTS_PER_JOB = 16
export const MAX_PENDING_JOB_IDS = 8
export const MAX_RETAINED_TERMINAL_JOBS = 32
const DESTINATION_PICKER_FAILURE_KEY = 'clone:browse'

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
}

export const useLocalCloneStore = defineStore('localClone', {
  state: (): LocalCloneState => (
    { jobs: {}, backgroundTaskIds: {}, pendingEvents: {}, starting: false, cancelling: {} }
  ),
  getters: {
    jobFor(state) {
      return (jobId: string): LocalCloneJobRecord | null => state.jobs[jobId] ?? null
    },
  },
  actions: {
    async subscribeProgress(isActive: () => boolean): Promise<() => void> {
      if (!isTauri()) return () => {}
      try {
        const stop = await getCurrentWindow().listen<unknown>(LOCAL_CLONE_PROGRESS_EVENT, event => {
          if (isActive() && isLocalCloneProgressEvent(event.payload)) this.applyProgressEvent(event.payload)
        })
        if (isActive()) cloneBackgroundTasksFor(this).resolveFailure({ kind: 'component-progress', repoPath: null,
          subject: LOCAL_CLONE_COPY.progressListener, identityKey: LOCAL_CLONE_LISTENER_TASK_KEY })
        return stop
      } catch {
        if (isActive()) this.reportListenerFailure()
        return () => {}
      }
    },
    async pickDestination(isCurrent: () => boolean): Promise<string | null> {
      try {
        const result = await commands.pickCloneDestination()
        if (!isCurrent()) return null
        if (result.status === 'error') {
          useMessagesStore().add({ key: DESTINATION_PICKER_FAILURE_KEY,
            identity: { kind: 'message', subject: DESTINATION_PICKER_FAILURE_KEY }, severity: 'error',
            source: CLONE_MODAL_COPY.title, text: result.error.message }, { replace: true })
          return null
        }
        useMessagesStore().dismissKey(DESTINATION_PICKER_FAILURE_KEY)
        return result.data
      } catch (reason: unknown) {
        if (isCurrent()) useMessagesStore().add({ key: DESTINATION_PICKER_FAILURE_KEY,
          identity: { kind: 'message', subject: DESTINATION_PICKER_FAILURE_KEY }, severity: 'error',
          source: CLONE_MODAL_COPY.title, text: errorMessage(reason, CLONE_MODAL_COPY.browseFailed) }, { replace: true })
        return null
      }
    },
    reportListenerFailure(): void {
      const tasks = cloneBackgroundTasksFor(this)
      const taskId = tasks.begin({ kind: 'component-progress', phase: 'running',
        subject: LOCAL_CLONE_COPY.progressListener, identityKey: LOCAL_CLONE_LISTENER_TASK_KEY })
      tasks.finishClone(taskId, 'failed', LOCAL_CLONE_COPY.notificationsUnavailable)
    },
    reportStartFailure(error: IpcError, draft: LocalCloneDraft): void {
      useMessagesStore().add({ key: JSON.stringify(['clone:local-start', draft.url, draft.destination]), severity: 'error', source: CLONE_MODAL_COPY.title,
        text: remoteCloneErrorMessage(error.remoteClone?.code, error.message) })
    },
    async startClone(draft: LocalCloneDraft): Promise<string | null> {
      if (this.starting) return null
      const tasks = cloneBackgroundTasksFor(this)
      this.starting = true
      try {
        const result = await commands.startLocalClone(buildCloneRequest(draft))
        if (result.status === 'error') {
          this.reportStartFailure(result.error, draft)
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
        const taskId = registerCloneBackgroundTask(tasks, insertedJob, LOCAL_CLONE_TASK_SCOPE, () => {
          void this.cancelClone(jobId).then(accepted => {
            const activeTaskId = this.backgroundTaskIds[jobId]
            if (activeTaskId !== undefined) tasks.setCancelling(activeTaskId, accepted)
          })
        })
        this.backgroundTaskIds[jobId] = taskId
        const activeTaskId = this.backgroundTaskIds[jobId]
        if (activeTaskId === undefined) throw new Error(LOCAL_CLONE_COPY.backgroundTaskInsertMissing)
        useMessagesStore().dismissKey(JSON.stringify(['clone:local-start', draft.url, draft.destination]))
        const buffered = this.pendingEvents[jobId]
        if (buffered !== undefined) {
          delete this.pendingEvents[jobId]
          for (const bufferedEvent of buffered) {
            if (TERMINAL_STATUSES.includes(insertedJob.status)) break
            applyCloneUpdate(insertedJob, bufferedEvent.update)
          }
          updateCloneBackgroundTask(tasks, activeTaskId, insertedJob, LOCAL_CLONE_FAILURE_COPY)
          if (TERMINAL_STATUSES.includes(insertedJob.status)) delete this.backgroundTaskIds[jobId]
          if (TERMINAL_STATUSES.includes(insertedJob.status)) {
            if (insertedJob.status === 'succeeded') useRecentRepositories().recordRepository(insertedJob.destination)
            this.pruneTerminalJobs()
          }
        }
        return jobId
      } catch (reason: unknown) {
        this.reportStartFailure(toIpcError(reason, String(reason)), draft)
        return null
      } finally {
        this.pendingEvents = {}
        this.starting = false
      }
    },
    async cancelClone(jobId: string): Promise<boolean> {
      const job = this.jobs[jobId]
      return cancelCloneJob({
        jobId, job, cancelling: this.cancelling,
        scope: 'local', failureLabel: LOCAL_CLONE_COPY.cancelRefused,
        call: () => commands.cancelLocalClone(jobId),
        isCurrent: candidate => this.jobs[jobId] === candidate && !TERMINAL_STATUSES.includes(candidate.status),
      })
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
        updateCloneBackgroundTask(cloneBackgroundTasksFor(this), taskId, job, LOCAL_CLONE_FAILURE_COPY)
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
