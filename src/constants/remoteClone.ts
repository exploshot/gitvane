import type { CloneCredentialMode, CloneDepthMode } from '@/types/generated/bindings'

// see NGG-285: mirrors crates/shared-types/src/remote_clone.rs, keep in sync.
export const REMOTE_CLONE_SCHEMA_VERSION = 1
export const REMOTE_CLONE_PROTOCOL_VERSION = 2
export const REMOTE_CLONE_PROGRESS_EVENT = 'remote-clone-progress-event'
export const REMOTE_CLONE_DEFAULT_CREDENTIAL_MODE: CloneCredentialMode = 'hostCredentials'
export const REMOTE_CLONE_DEFAULT_DEPTH_MODE: CloneDepthMode = 'full'

export const REMOTE_CLONE_LIMITS = {
  urlBytes: 2048,
  destinationBytes: 4096,
} as const

export type CloneStageWire = 'starting' | 'counting' | 'compressing' | 'receiving' | 'resolving' | 'checkingOut'
export type CloneFailureWire =
  | 'destinationRefused' | 'destinationConflict' | 'authenticationRejected'
  | 'hostUnreachable' | 'gitFailed' | 'daemonRefused'

export const CLONE_STAGES: readonly CloneStageWire[] =
  ['starting', 'counting', 'compressing', 'receiving', 'resolving', 'checkingOut']
export const CLONE_FAILURES: readonly CloneFailureWire[] =
  ['destinationRefused', 'destinationConflict', 'authenticationRejected', 'hostUnreachable', 'gitFailed', 'daemonRefused']

export const REMOTE_CLONE_STAGE_COPY: Record<CloneStageWire, string> = {
  starting: 'Starting…',
  counting: 'Counting objects…',
  compressing: 'Compressing objects…',
  receiving: 'Receiving objects…',
  resolving: 'Resolving deltas…',
  checkingOut: 'Checking out files…',
}

export const REMOTE_CLONE_FAILURE_COPY: Record<CloneFailureWire, string> = {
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
  trigger: 'Clone to Remote',
  triggerLabel: 'Clone a repository to this remote host',
  dialogTitle: 'Clone to remote host',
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
  cancelFailed: 'Could not cancel the clone.',
  notificationsUnavailable: 'Remote clone progress notifications unavailable.',
} as const

// see NGG-285: RemoteCloneRefusal (crates/shared-errors/src/remote_clone.rs)
// derives no specta::Type and IpcError carries no typed remote-clone detail
// field, only a generic "remote_clone" code plus this literal Display text.
export const REMOTE_CLONE_REFUSAL_MESSAGE_COPY: Record<string, string> = {
  'clone schema version is not supported': 'This build of GitVane cannot start this clone request.',
  'clone url is malformed or unsafe': 'Enter a valid, safe repository URL.',
  'clone url transport is not supported': 'Only ssh:// and https:// repository URLs are supported.',
  'clone destination is malformed or unsafe': 'Enter a valid, safe destination path on the remote host.',
  'clone progress frame is malformed': 'The remote host sent an invalid clone progress update.',
  'clone progress sequence is stale or discontinuous': 'Lost track of clone progress; the connection may be unstable.',
  'clone progress stage moved backwards': 'Lost track of clone progress; the connection may be unstable.',
  'clone job capacity for this session is exhausted': 'Too many clones are already running on this connection.',
  'clone job already delivered its terminal update': 'This clone has already finished.',
}

// see NGG-62 precedent (remoteConnect.ts): an unmapped refusal must never
// render blank - fall back to the raw backend message, never silence it.
export function remoteCloneErrorMessage(message: string): string {
  return REMOTE_CLONE_REFUSAL_MESSAGE_COPY[message] ?? message
}
