export const WORKER_LIMITS = {
  profiles: 32, profileIdBytes: 64, labelBytes: 256, inputBytes: 256 * 1024,
  frameBytes: 16 * 1024, logBytes: 256 * 1024, logRecords: 256,
  runs: 16, earlyLeases: 4, endpointBytes: 4096,
} as const

export const WORKER_SUCCESS_EXIT_CODE = 0

export const WORKER_COPY = {
  heading: 'Remote worker', profile: 'Worker profile', task: 'Task input', launch: 'Launch worker',
  empty: 'No approved worker profiles are configured on this host.',
  loading: 'Loading worker profiles…', waiting: 'Waiting for a private output connection.',
  unavailable: 'Worker output is unavailable. Reconnect before launching another worker.',
  failed: 'The worker request failed.', invalid: 'The worker response could not be validated.',
  busy: 'This worktree is reserved or its lease status is not confirmed.',
  running: 'Running', starting: 'Starting…', finished: 'Finished', logs: 'Worker output',
  truncated: 'Earlier output was truncated.', interrupted: 'The connection ended; worker status is unknown.',
  capacity: 'The worker output limit was reached.', inputInvalid: 'Enter a task within the permitted size.',
  provisioning: 'Preparing contained worker resources…',
  bundleFailedVerification: 'The guest resource bundle failed verification.',
  awaitingRelease: 'Waiting for the authoritative lease state before restoring worktree controls.',
  earlyRunInsertMissing: 'The early worker run was not readable immediately after insertion.',
} as const

export function workerOutcomeLabel(outcome: import('@/types/generated/bindings').RemoteWorkerOutcome): string {
  switch (outcome.kind) {
    case 'exited': return `Exited with code ${outcome.code}`
    case 'signaled': return `Stopped by signal ${outcome.signal}`
    case 'fenced': return 'Stopped by the lease authority'
    case 'launchFailed': return 'Worker launch failed'
  }
}
