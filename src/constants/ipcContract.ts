export const IPC_CONTRACT_COPY = {
  heading: 'Bindings out of date',
  recovery: 'The app and generated IPC bindings disagree. Run make generate-types, then restart the dev app.',
} as const

export const IPC_JOB_CANCELLED_ERROR_CODE = 'job_cancelled'
export const IPC_JOB_SUPERSEDED_ERROR_CODE = 'job_superseded'
export const IPC_CANCELLED_ERROR_CODE = 'cancelled'
export const IPC_SUPERSEDED_ERROR_CODE = 'superseded'

export const IPC_CONTRACT_MISMATCH_PATTERNS = [
  /^unknown command\b/i,
  /^command\s+[`'"]?\S+[`'"]?\s+not found\b/i,
  /^invalid args\b.*\bfor command\b/i,
  /^failed to deserialize\b/i,
] as const
