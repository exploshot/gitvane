import {
  REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE, REMOTE_CLONE_DEFAULT_DEPTH_MODE, REMOTE_CLONE_SCHEMA_VERSION,
} from '@/constants/remoteClone'
import type { CloneJobStatus, CloneProgressJob } from '@/stores/remoteClone'
import type { CloneJobUpdate, RemoteCloneRequest } from '@/types/generated/bindings'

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
