import { BACKGROUND_TASK_DEADLINE_MS } from '@/constants/backgroundTasks'
import { TRANSIENT_BUSY_CODES, TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'

export const IPC_CONTRACT_COPY = {
  heading: 'Bindings out of date',
  recovery: 'The app and generated IPC bindings disagree. Run make generate-types, then restart the dev app.',
  waitAbandoned: 'The request stopped waiting for a busy resource.',
  waitDeadlineExceeded: 'The request kept waiting for a busy resource and was stopped.',
} as const

export const IPC_JOB_QUEUE_DEADLINE_ERROR_CODE = 'job_queue_deadline_exceeded'
export const IPC_JOB_RUN_DEADLINE_ERROR_CODE = 'job_run_deadline_exceeded'
export const IPC_TRANSIENT_WAIT_DEADLINE_MS = BACKGROUND_TASK_DEADLINE_MS

export const IPC_JOB_CANCELLED_ERROR_CODE = TRANSIENT_ERROR_CODE.jobCancelled
export const IPC_JOB_SUPERSEDED_ERROR_CODE = TRANSIENT_ERROR_CODE.jobSuperseded
export const IPC_CANCELLED_ERROR_CODE = TRANSIENT_ERROR_CODE.cancelled
export const IPC_SUPERSEDED_ERROR_CODE = TRANSIENT_ERROR_CODE.superseded
export const IPC_SCHEDULER_SATURATED_ERROR_CODE = TRANSIENT_ERROR_CODE.schedulerSaturated
export const IPC_BUSY_ERROR_CODES = TRANSIENT_BUSY_CODES

export const IPC_GRAPH_CURSOR_ERROR_CODE = 'graph_cursor'

export const IPC_CONTRACT_MISMATCH_PATTERNS = [
  /^unknown command\b/i,
  /^command\s+[`'"]?\S+[`'"]?\s+not found\b/i,
  /^invalid args\b.*\bfor command\b/i,
  /^failed to deserialize\b/i,
] as const
