import { defineStore } from 'pinia'

import { LOCAL_CLONE_COPY } from '@/constants/localClone'
import {
  REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE, REMOTE_CLONE_DEFAULT_DEPTH_MODE, REMOTE_CLONE_SCHEMA_VERSION,
} from '@/constants/remoteClone'
import { commands } from '@/types/generated/bindings'
import type { CloneJobStatus, CloneProgressJob } from '@/stores/remoteClone'
import type { IpcError, LocalCloneProgressEvent, RemoteCloneRequest } from '@/types/generated/bindings'

const TERMINAL_STATUSES: readonly CloneJobStatus[] = ['succeeded', 'cancelled', 'failed']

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
  listenerError: string | null
}

function buildRequest(draft: LocalCloneDraft): RemoteCloneRequest {
  return {
    schemaVersion: REMOTE_CLONE_SCHEMA_VERSION,
    url: draft.url,
    destination: draft.destination,
    credentialMode: REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE,
    depthMode: REMOTE_CLONE_DEFAULT_DEPTH_MODE,
  }
}

// see NGG-335 review B1: the worker can publish Finished before the
// start_local_clone response reaches this store, so this mutation is shared
// by both the live-event path and the buffered-replay path in startClone.
function applyEventToJob(job: LocalCloneJobRecord, event: LocalCloneProgressEvent): void {
  if (event.update.kind === 'progress') {
    job.status = 'running'
    job.stage = event.update.value.stage
    job.completedUnits = event.update.value.completedUnits
    job.totalUnits = event.update.value.totalUnits
    return
  }
  const completion = event.update.value
  if (completion.type === 'succeeded') {
    job.status = 'succeeded'
    job.headOid = completion.headOid
    job.destination = completion.destination
  } else if (completion.type === 'cancelled') {
    job.status = 'cancelled'
  } else {
    job.status = 'failed'
    job.failure = completion.failure
    job.failureDetail = completion.detail
  }
}

export const useLocalCloneStore = defineStore('localClone', {
  state: (): LocalCloneState => (
    { jobs: {}, pendingEvents: {}, starting: false, cancelling: {}, startError: null, listenerError: null }
  ),
  getters: {
    jobFor(state) {
      return (jobId: string): LocalCloneJobRecord | null => state.jobs[jobId] ?? null
    },
  },
  actions: {
    async startClone(draft: LocalCloneDraft): Promise<string | null> {
      this.startError = null
      if (this.starting) return null
      this.starting = true
      try {
        const result = await commands.startLocalClone(buildRequest(draft))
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
        const buffered = this.pendingEvents[jobId]
        if (buffered !== undefined) {
          delete this.pendingEvents[jobId]
          for (const bufferedEvent of buffered) {
            if (TERMINAL_STATUSES.includes(insertedJob.status)) break
            applyEventToJob(insertedJob, bufferedEvent)
          }
        }
        return jobId
      } catch (reason: unknown) {
        this.startError = { code: 'ipc', message: reason instanceof Error ? reason.message : String(reason) }
        return null
      } finally {
        this.starting = false
      }
    },
    async cancelClone(jobId: string): Promise<boolean> {
      const job = this.jobs[jobId]
      if (job === undefined || TERMINAL_STATUSES.includes(job.status) || this.cancelling[jobId] === true) return false
      this.cancelling[jobId] = true
      try {
        const result = await commands.cancelLocalClone(jobId)
        if (result.status === 'error' || !result.data.accepted) return false
        job.status = 'cancelling'
        return true
      } catch {
        return false
      } finally {
        delete this.cancelling[jobId]
      }
    },
    applyProgressEvent(event: LocalCloneProgressEvent): void {
      const job = this.jobs[event.jobId]
      if (job === undefined) {
        const buffered = this.pendingEvents[event.jobId] ?? []
        buffered.push(event)
        this.pendingEvents[event.jobId] = buffered
        return
      }
      if (TERMINAL_STATUSES.includes(job.status)) return
      applyEventToJob(job, event)
    },
  },
})
