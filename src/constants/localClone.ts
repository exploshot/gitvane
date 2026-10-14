import type { CloneFailure } from '@/types/generated/bindings'

export const LOCAL_CLONE_TASK_SCOPE = 'local'
export const LOCAL_CLONE_LISTENER_TASK_KEY = 'local-clone-progress-listener'

// see NGG-335 review B/N1: local_clone.rs clones onto this machine, not a
// remote host - constants/remoteClone.ts copy that names "the remote host"
// is wrong here and must not be reused for the Local tab.
export const LOCAL_CLONE_COPY = {
  destinationPlaceholder: '/path/to/repo',
  destinationInvalid: 'Enter an absolute destination path on this machine.',
  notificationsUnavailable: 'Local clone progress notifications unavailable.',
  progressListener: 'Local clone progress notifications',
  jobInsertMissing: 'Local clone job was not readable immediately after insertion.',
  backgroundTaskInsertMissing: 'Local clone background task was not readable immediately after insertion.',
  open: 'Open cloned repository',
  openFailed: 'The cloned repository could not be opened.',
  cancelRefused: 'The clone could not be cancelled.',
} as const

export const LOCAL_CLONE_FAILURE_COPY: Record<CloneFailure, string> = {
  destinationRefused: 'The destination path was refused.',
  destinationConflict: 'Something already exists at that destination.',
  authenticationRejected: 'The clone credentials were rejected.',
  hostUnreachable: 'The repository could not be reached during the clone.',
  gitFailed: 'The git clone process failed.',
  daemonRefused: 'The local clone request was refused.',
}
