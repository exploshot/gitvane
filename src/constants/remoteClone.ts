import type { CloneCredentialMode, CloneDepthMode, CloneFailure, CloneStage, RemoteCloneFailureCode } from '@/types/generated/bindings'

// see NGG-285: mirrors crates/shared-types/src/remote_clone.rs.
export const REMOTE_CLONE_SCHEMA_VERSION = 1
export const REMOTE_CLONE_PROGRESS_EVENT = 'remote-clone-progress-event'
export const REMOTE_CLONE_LISTENER_TASK_KEY = 'remote-clone-progress-listener'
// see NGG-346: crates/shared-types/src/remote_clone.rs:30
export const LOCAL_CLONE_PROGRESS_EVENT = 'local-clone-progress-event'
export const REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE: CloneCredentialMode = 'hostCredentials'
export const REMOTE_CLONE_DEFAULT_DEPTH_MODE: CloneDepthMode = 'full'

export const REMOTE_CLONE_LIMITS = {
  urlBytes: 2048,
  destinationBytes: 4096,
} as const

export const CLONE_STAGES: readonly CloneStage[] =
  ['starting', 'counting', 'compressing', 'receiving', 'resolving', 'checkingOut']
export const CLONE_FAILURES: readonly CloneFailure[] =
  ['destinationRefused', 'destinationConflict', 'authenticationRejected', 'hostUnreachable', 'gitFailed', 'daemonRefused']

export const REMOTE_CLONE_STAGE_COPY: Record<CloneStage, string> = {
  starting: 'Starting…',
  counting: 'Counting objects…',
  compressing: 'Compressing objects…',
  receiving: 'Receiving objects…',
  resolving: 'Resolving deltas…',
  checkingOut: 'Checking out files…',
}

export const REMOTE_CLONE_FAILURE_COPY: Record<CloneFailure, string> = {
  destinationRefused: 'The destination path was refused by the remote host.',
  destinationConflict: 'Something already exists at that destination on the remote host.',
  authenticationRejected: 'The remote host rejected the clone credentials.',
  hostUnreachable: 'The remote host could not be reached during the clone.',
  gitFailed: 'The remote git clone process failed.',
  daemonRefused: 'The remote daemon refused to run the clone.',
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).length
}

export function isCloneUrlCandidate(value: string): boolean {
  return value.trim().length > 0 && byteLength(value) <= REMOTE_CLONE_LIMITS.urlBytes
}

export function isCloneDestinationCandidate(value: string): boolean {
  return value.startsWith('/') && value.length > 1 && byteLength(value) <= REMOTE_CLONE_LIMITS.destinationBytes
}

export const REMOTE_CLONE_COPY = {
  url: 'Repository URL',
  urlPlaceholder: 'https://example.com/org/repo.git',
  destination: 'Destination path',
  destinationPlaceholder: '/home/user/repo',
  start: 'Start clone',
  starting: 'Starting…',
  cancel: 'Cancel',
  cancelClone: 'Cancel clone',
  cancelling: 'Cancelling…',
  close: 'Close',
  dismiss: 'Dismiss',
  succeeded: 'Clone completed.',
  cancelled: 'Clone cancelled.',
  urlInvalid: 'Enter a repository URL.',
  destinationInvalid: 'Enter an absolute destination path on the remote host.',
  startFailed: 'Could not start the clone.',
  failureSource: 'Clone',
  cancelFailed: 'Could not cancel the clone.',
  jobInsertMissing: 'Remote clone job was not readable immediately after insertion.',
  notificationsUnavailable: 'Remote clone progress notifications unavailable.',
  progressListener: 'Remote clone progress notifications',
} as const

// see NGG-285: keyed by the typed RemoteCloneFailureCode carried on
// IpcError.remoteClone, not the RemoteCloneRefusal Display text.
export const REMOTE_CLONE_REFUSAL_COPY: Record<RemoteCloneFailureCode, string> = {
  invalidSchemaVersion: 'This build of GitVane cannot start this clone request.',
  invalidUrl: 'Enter a valid, safe repository URL.',
  embeddedCredentials: 'Remove embedded credentials from the clone URL. Use host credentials instead.',
  unsupportedTransport: 'Only SSH and HTTPS repository URLs are supported.',
  invalidDestination: 'Enter a valid, safe destination path on the remote host.',
  invalidFrame: 'The remote host sent an invalid clone progress update.',
  staleSequence: 'Lost track of clone progress; the connection may be unstable.',
  stageRegressed: 'Lost track of clone progress; the connection may be unstable.',
  jobCapacity: 'Too many clones are already running on this connection.',
  terminalAlreadyDelivered: 'This clone has already finished.',
  unknownJob: 'The clone job was not found on the remote host.',
  consentDeclined: 'The local access permission was declined.',
}

// see NGG-62 precedent (remoteConnect.ts): an unmapped or absent code must
// never render blank - fall back to the raw backend message.
export function remoteCloneErrorMessage(code: string | undefined, fallback: string): string {
  if (code === undefined) return fallback
  const known = (REMOTE_CLONE_REFUSAL_COPY as Record<string, string | undefined>)[code]
  return known ?? fallback
}
