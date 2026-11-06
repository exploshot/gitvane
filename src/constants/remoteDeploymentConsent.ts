import type { IpcError, RemoteDeploymentTarget } from '@/types/generated/bindings'
import { remoteConnectFailurePrimaryMessage } from '@/constants/remoteConnect'
import { pluralize, pluralNoun } from '@/utils/pluralize'

// see NGG-277: mirrors crates/shared-types/src/remote_consent.rs
// REMOTE_CONSENT_SCHEMA_VERSION, a distinct wire schema from remote connect.
export const REMOTE_CONSENT_SCHEMA_VERSION = 1

const REMOTE_CONSENT_GRANTS_UNREADABLE_PREFIX = 'remote-consent-grants:unreadable:'
export const REMOTE_CONSENT_GRANTS_MESSAGE_IDENTITY = {
  unreadablePrefix: REMOTE_CONSENT_GRANTS_UNREADABLE_PREFIX,
  unreadable: (count: number) => `${REMOTE_CONSENT_GRANTS_UNREADABLE_PREFIX}${count}`,
  revoke: (identity: string) => `remote-consent-grants:revoke:${identity}`,
  read: 'remote-consent-grants:read',
  stale: (identity: string) => `remote-consent-grants:stale:${identity}`,
} as const

export const REMOTE_CONSENT_MESSAGE_IDENTITY = {
  bundle: (identity: string) => `remote-consent:bundle:${identity}`,
  grant: (identity: string) => `remote-consent:grant:${identity}`,
} as const

export function buildRemoteDeploymentTarget(destination: { host: string; user: string; port: number }): RemoteDeploymentTarget {
  return {
    schemaVersion: REMOTE_CONSENT_SCHEMA_VERSION,
    host: destination.host,
    user: destination.user.length > 0 ? destination.user : null,
    port: destination.port,
  }
}

export function remoteDeploymentConsentKey(target: Pick<RemoteDeploymentTarget, 'host' | 'user' | 'port'> & { proxyCommand?: string | null; proxyJump?: string | null }): string {
  return JSON.stringify([target.host, target.user, target.port, target.proxyCommand ?? null, target.proxyJump ?? null])
}

const SHA256_DISPLAY_PREFIX_CHARS = 12
const SHA256_DISPLAY_SUFFIX_CHARS = 8
const STAGING_POLICY_REFUSAL_EXIT_CODE = 125

// see NGG-277: the full digest is the thing being approved - this only
// shortens what is SHOWN, the copy button and title attribute still carry
// the complete value.
export function truncatedSha256(value: string): string {
  if (value.length <= SHA256_DISPLAY_PREFIX_CHARS + SHA256_DISPLAY_SUFFIX_CHARS) return value
  return `${value.slice(0, SHA256_DISPLAY_PREFIX_CHARS)}…${value.slice(-SHA256_DISPLAY_SUFFIX_CHARS)}`
}

export const REMOTE_CONSENT_COPY = {
  title: 'Approve remote deployment',
  containedTitle: 'Approve contained worker resources',
  containedIntro: 'Review the verified guest resources needed for this contained task. They will be staged on this host after approval.',
  reapprovalTitle: 'Approve the updated daemon build',
  firstApprovalIntro: 'GitVane has not been approved to deploy its remote daemon to this host yet. Review exactly what will happen, then approve or decline.',
  // see NGG-277: consentArtifactUnapproved means an EARLIER approval exists
  // for a different build - say so explicitly, this is not a first ask.
  reapprovalIntro: 'You previously approved a different GitVane daemon build for this host. That approval does not cover this build, so this is a new approval, not a repeat of your last one.',
  preparingJob: 'Preparing remote approval details',
  prepareFailedPrefix: 'Could not prepare the approval details: ',
  sshDiscoveryFailed: 'SSH could not verify or reach this host, or authentication failed. Check the host and port, run ssh once to accept its host key, and check that your key is loaded in the SSH agent.',
  stagingPolicyRefused: 'SSH connected, but this host did not pass GitVane’s deployment safety checks. Check that its OS and architecture are supported, a SHA-256 tool is available, and your home and temporary directories have safe permissions.',
  unexpectedCapabilityOutput: 'The host returned unexpected capability output. Check shell startup (rc) files for extra stdout, and verify the reported OS, architecture, user ID, and runtime path.',
  destinationHeading: 'Destination',
  host: 'Host',
  user: 'User',
  port: 'Port',
  proxyCommand: 'SSH proxy command',
  proxyJump: 'SSH jump host',
  configuredPort: 'From SSH configuration',
  defaultUser: '(your SSH login)',
  stagingHeading: 'What gets written to the host',
  installedDaemonHeading: 'Installed daemon build',
  containedCleanup: 'The guest image remains in the private runtime data directory; sidecars remain in the private daemon installation. Temporary upload files are removed after staging completes; an interrupted upload may leave partial resources behind.',
  stagingPath: 'Staging path',
  executableName: 'Executable name',
  runtimePath: 'Runtime path',
  runsAsUser: 'Runs as your own SSH account — GitVane does not escalate privileges on this host.',
  artifactsHeading: 'Daemon build being approved',
  resourcesHeading: 'Guest resources being approved',
  containedMissing: 'Contained tasks are unavailable while the guest resource bundle is missing. A task request checks again before launch.',
  containedFailedVerification: 'Contained tasks are unavailable on this host: the guest resource bundle failed verification.',
  containedAvailable: 'Verified guest resources are ready to stage when a contained task is requested.',
  containedUnknown: 'Contained task availability has not been checked.',
  resourcePath: 'File',
  artifactTarget: 'Platform',
  artifactVersion: 'Version',
  artifactProtocol: 'Protocol version',
  artifactDigest: 'SHA-256 digest',
  artifactSize: 'Size',
  bytesSuffix: 'bytes',
  copyDigest: 'Copy the full digest',
  digestCopied: 'Copied',
  digestCopyFailed: 'Could not copy the digest',
  missingResourceBundleStatus: 'Could not prepare the approval details: the remote resource bundle status is missing. Retry to refresh the approval details.',
  cleanupHeading: 'Staging cleanup',
  approve: 'Approve and connect',
  grantingJob: 'Recording remote approval',
  decline: 'Decline',
  declineLabel: 'Decline and close without approving',
  grantFailedPrefix: 'Could not record your approval: ',
} as const

export function remoteContainedTaskAvailability(status: 'unknown' | 'missing' | 'failedVerification' | 'available'): string {
  switch (status) {
    case 'missing': return REMOTE_CONSENT_COPY.containedMissing
    case 'failedVerification': return REMOTE_CONSENT_COPY.containedFailedVerification
    case 'available': return REMOTE_CONSENT_COPY.containedAvailable
    case 'unknown': return REMOTE_CONSENT_COPY.containedUnknown
  }
}

export function remoteConsentPrepareErrorMessage(error: IpcError): string {
  const failure = error.remoteConnect
  if (failure !== null && failure !== undefined) {
    if (failure.phase === 'capability' && failure.code === 'processExited') {
      return failure.exitCode === STAGING_POLICY_REFUSAL_EXIT_CODE
        ? REMOTE_CONSENT_COPY.stagingPolicyRefused
        : REMOTE_CONSENT_COPY.sshDiscoveryFailed
    }
    if (failure.phase === 'capability' && failure.code === 'unsupportedHost') {
      return REMOTE_CONSENT_COPY.unexpectedCapabilityOutput
    }
    return remoteConnectFailurePrimaryMessage(failure)
  }
  return error.message
}

// see NGG-277: the DTO carries stagingRemovedAfterLaunch AND
// stagingMayRemainAfterInterruptedUpload as two independent facts - never
// collapse this to "always removed". Every combination gets true wording.
export function remoteConsentCleanupCopy(removedAfterLaunch: boolean, mayRemainAfterInterruptedUpload: boolean): string {
  if (removedAfterLaunch && mayRemainAfterInterruptedUpload) {
    return 'Staging files on the host are removed automatically once the daemon launches. If the upload is interrupted — for example the SSH connection is killed outright, or the remote cleanup command itself fails — the staging directory can be left behind and may need manual removal.'
  }
  if (removedAfterLaunch) {
    return 'Staging files on the host are removed automatically once the daemon launches.'
  }
  if (mayRemainAfterInterruptedUpload) {
    return 'Staging files on the host are not guaranteed to be removed after launch, and an interrupted upload can leave the staging directory behind.'
  }
  return 'GitVane does not guarantee staging files are removed from the host at any point.'
}

export const REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY = {
  configuredPort: 'SSH config',
  proxyCommand: 'SSH proxy command',
  proxyJump: 'SSH jump host',
  heading: 'Remote deployment approvals',
  description: 'Every host you have approved GitVane to deploy its remote daemon to. Revoke a host to require approval again before GitVane deploys to it.',
  loading: 'Loading remote deployment approvals…',
  empty: 'No hosts are approved for remote deployment yet.',
  retry: 'Retry',
  unreadable: (count: number) => `${pluralize(count, 'saved approval record')} could not be read and ${pluralNoun(count, 'is', 'are')} not shown here.`,
  granted: 'Approved',
  build: 'Build',
  revoke: 'Revoke',
  revoking: 'Revoking…',
  confirmTitle: (host: string) => `Revoke deployment approval for ${host}?`,
  confirmBody: 'The next connect to this host will ask for approval again before GitVane deploys its remote daemon.',
  confirmCancel: 'Cancel',
  confirmConfirm: 'Revoke approval',
  staleNotice: 'That approval was already gone. The list below is now current.',
} as const
