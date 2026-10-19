import {
  REMOTE_CLONE_COPY, REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE, REMOTE_CLONE_DEFAULT_DEPTH_MODE,
  REMOTE_CLONE_SCHEMA_VERSION, REMOTE_CLONE_STAGE_COPY,
} from '@/constants/remoteClone'
import type { CloneJobStatus, CloneProgressJob } from '@/stores/remoteClone'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { CLONE_MODAL_COPY } from '@/constants/clone'
import type { CloneFailure, CloneJobUpdate, IpcError, RemoteCloneRequest } from '@/types/generated/bindings'
import { toIpcError } from '@/utils/ipcError'

export const TERMINAL_STATUSES: readonly CloneJobStatus[] = ['succeeded', 'cancelled', 'failed']
type CloneBackgroundTasks = ReturnType<typeof useBackgroundTasksStore>
const backgroundTasksByOwner = new WeakMap<object, CloneBackgroundTasks>()

export function cloneBackgroundTasksFor(owner: object): CloneBackgroundTasks {
  const existing = backgroundTasksByOwner.get(owner)
  if (existing !== undefined) return existing
  const tasks = useBackgroundTasksStore()
  backgroundTasksByOwner.set(owner, tasks)
  return tasks
}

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
    if (job.status !== 'cancelling') job.status = 'running'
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

export function registerCloneBackgroundTask(tasks: CloneBackgroundTasks, job: CloneProgressJob, scope: string, cancel: () => void): BackgroundTaskId {
  return tasks.begin({
    phase: 'running', kind: 'clone', subject: job.destination,
    identityKey: `${scope}:${job.jobId}`, cancel,
  })
}

function publishCloneCancellationError(messages: ReturnType<typeof useMessagesStore>, scope: CloneCancellationScope,
  jobId: string, message: string): void {
  messages.add({ key: JSON.stringify(['clone-cancel', scope, jobId]),
    severity: 'error', source: CLONE_MODAL_COPY.title, text: message })
}

type CloneCancellationScope = 'local' | 'remote'

type CloneCancellationResult =
  | { status: 'error'; error: IpcError }
  | { status: 'ok'; data: { accepted: boolean } }

interface CloneCancellationOptions<TJob extends CloneProgressJob> {
  jobId: string
  job: TJob | undefined
  cancelling: Record<string, boolean>
  scope: CloneCancellationScope
  failureLabel: string
  call: (job: TJob) => Promise<CloneCancellationResult>
  isCurrent: (job: TJob) => boolean
}

export async function cancelCloneJob<TJob extends CloneProgressJob>(
  options: CloneCancellationOptions<TJob>,
): Promise<boolean> {
  const { jobId, job, cancelling, scope, failureLabel, call, isCurrent } = options
  const messages = useMessagesStore()
  if (job === undefined || TERMINAL_STATUSES.includes(job.status) || job.status === 'cancelling'
    || cancelling[jobId] === true
    || !isCurrent(job)) return false
  cancelling[jobId] = true
  try {
    const result = await call(job)
    if (!isCurrent(job)) return false
    if (result.status === 'error') {
      publishCloneCancellationError(messages, scope, jobId, result.error.message)
      return false
    }
    if (!result.data.accepted) {
      publishCloneCancellationError(messages, scope, jobId, failureLabel)
      return false
    }
    if (!TERMINAL_STATUSES.includes(job.status)) job.status = 'cancelling'
    messages.dismissKey(JSON.stringify(['clone-cancel', scope, jobId]))
    return true
  } catch (reason: unknown) {
    if (isCurrent(job)) {
      publishCloneCancellationError(messages, scope, jobId, toIpcError(reason, failureLabel).message)
    }
    return false
  } finally {
    delete cancelling[jobId]
  }
}

export function updateCloneBackgroundTask(tasks: CloneBackgroundTasks, id: BackgroundTaskId, job: CloneProgressJob,
  failureCopy: Record<CloneFailure, string>): void {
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
