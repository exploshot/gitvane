import {
  REMOTE_CLONE_COPY, REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE, REMOTE_CLONE_DEFAULT_DEPTH_MODE,
  REMOTE_CLONE_SCHEMA_VERSION, REMOTE_CLONE_STAGE_COPY,
} from '@/constants/remoteClone'
import type { CloneJobStatus, CloneProgressJob } from '@/stores/remoteClone'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { CLONE_MODAL_COPY } from '@/constants/clone'
import type { CloneFailure, CloneJobUpdate, RemoteCloneRequest } from '@/types/generated/bindings'

export const TERMINAL_STATUSES: readonly CloneJobStatus[] = ['succeeded', 'cancelled', 'failed']

export function buildCloneRequest(draft: { url: string; destination: string }): RemoteCloneRequest {
  return {
    schemaVersion: REMOTE_CLONE_SCHEMA_VERSION,
    url: draft.url,
    destination: draft.destination,
    credentialMode: REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE,
    depthMode: REMOTE_CLONE_DEFAULT_DEPTH_MODE,
  }
}

// see NGG-335 review B1: the worker can publish Finished before the
// start_local_clone response reaches the store, so this mutation is shared
// by both the live-event path and the buffered-replay path in startClone.
export function applyCloneUpdate(job: CloneProgressJob & { headOid: string | null }, update: CloneJobUpdate): void {
  if (update.kind === 'progress') {
    job.status = 'running'
    job.stage = update.value.stage
    job.completedUnits = update.value.completedUnits
    job.totalUnits = update.value.totalUnits
    return
  }
  const completion = update.value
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

export function registerCloneBackgroundTask(job: CloneProgressJob, scope: string, cancel: () => void): BackgroundTaskId {
  return useBackgroundTasksStore().begin({
    phase: 'running', kind: 'clone', subject: job.destination,
    identityKey: `${scope}:${job.jobId}`, cancel,
  })
}

export function publishCloneCancellationError(scope: string, jobId: string, message: string): void {
  useMessagesStore().add({ key: JSON.stringify(['clone-cancel', scope, jobId]),
    severity: 'error', source: CLONE_MODAL_COPY.title, text: message })
}

export function updateCloneBackgroundTask(id: BackgroundTaskId, job: CloneProgressJob,
  failureCopy: Record<CloneFailure, string>): void {
  const tasks = useBackgroundTasksStore()
  tasks.report(id, job.completedUnits, job.totalUnits)
  if (job.status === 'failed') {
    tasks.describe(id, job.failureDetail)
    tasks.finishClone(id, 'failed', job.failure === null ? REMOTE_CLONE_COPY.startFailed : failureCopy[job.failure])
  } else if (job.status === 'succeeded' || job.status === 'cancelled') {
    tasks.finishClone(id, job.status === 'succeeded' ? 'finished' : 'cancelled', undefined,
      job.status === 'succeeded' ? job.destination : undefined)
  } else if (job.stage !== null) {
    tasks.describe(id, REMOTE_CLONE_STAGE_COPY[job.stage])
  }
}
