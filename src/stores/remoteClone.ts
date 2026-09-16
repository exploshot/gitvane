import { defineStore } from 'pinia'

import { CLONE_REMOTE_CONNECT_RETURN_INTENT } from '@/constants/clone'
import {
  REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE, REMOTE_CLONE_DEFAULT_DEPTH_MODE, REMOTE_CLONE_SCHEMA_VERSION,
} from '@/constants/remoteClone'
import { commands } from '@/types/generated/bindings'
import type { CloneFailure, CloneProgressFrame, CloneStage, IpcError, RemoteCloneRequest } from '@/types/generated/bindings'

export type CloneJobStatus = 'starting' | 'running' | 'cancelling' | 'succeeded' | 'cancelled' | 'failed'

const TERMINAL_STATUSES: readonly CloneJobStatus[] = ['succeeded', 'cancelled', 'failed']

// see NGG-335: the shape GcCloneProgress.vue renders, shared by the remote
// (session/incarnation-scoped) and local (single-host) clone job records.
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
  starting: boolean
  cancelling: Record<string, boolean>
  startError: IpcError | null
  remoteConnectReturnIntent: string | null
}

function buildRequest(draft: CloneDraft): RemoteCloneRequest {
  return {
    schemaVersion: REMOTE_CLONE_SCHEMA_VERSION,
    url: draft.url,
    destination: draft.destination,
    credentialMode: REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE,
    depthMode: REMOTE_CLONE_DEFAULT_DEPTH_MODE,
  }
}

export const useRemoteCloneStore = defineStore('remoteClone', {
  state: (): RemoteCloneState => ({ jobs: {}, starting: false, cancelling: {}, startError: null, remoteConnectReturnIntent: null }),
  getters: {
    jobFor(state) {
      return (jobId: string): CloneJobRecord | null => state.jobs[jobId] ?? null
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
      this.starting = true
      try {
        const result = await commands.startRemoteClone(sessionId, incarnation, buildRequest(draft))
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
        const result = await commands.cancelRemoteClone(job.sessionId, job.incarnation, jobId)
        if (result.status === 'error' || !result.data.accepted) return false
        job.status = 'cancelling'
        return true
      } catch {
        return false
      } finally {
        delete this.cancelling[jobId]
      }
    },
    applyProgressFrame(frame: CloneProgressFrame): void {
      const job = this.jobs[frame.jobId]
      if (job === undefined || job.sessionId !== frame.sessionId || job.incarnation !== frame.incarnation) return
      if (TERMINAL_STATUSES.includes(job.status)) return
      const sequence = Number(frame.sequence)
      if (!Number.isSafeInteger(sequence) || sequence <= job.lastSequence) return
      job.lastSequence = sequence
      if (frame.update.kind === 'progress') {
        job.status = 'running'
        job.stage = frame.update.value.stage
        job.completedUnits = frame.update.value.completedUnits
        job.totalUnits = frame.update.value.totalUnits
        return
      }
      const completion = frame.update.value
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
    },
  },
})
