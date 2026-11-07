import type { StatusTone } from '@/constants/shell'
import type { RemoteConnectFailure, RemoteConnectFailureCode, RemoteLossLimit, RemoteLossSide, SshConfigHost } from '@/types/generated/bindings'

// see NGG-244
export const REMOTE_CONNECT_SCHEMA_VERSION = 1
export const REMOTE_REPOSITORY_LISTENER_TASK_KEY = 'remote-repository-listener'
export const REMOTE_RESOURCE_STAGING_CANCEL_REASON = 'requestedByUser' as const
export const REMOTE_CONNECT_FAILURE_SCHEMA_VERSION = 3
// see NGG-244
export const REMOTE_HOST_SPECS_SCHEMA_VERSION = 1
export const REMOTE_CONNECT_LIMITS = {
  hostBytes: 253,
  userBytes: 64,
  pathBytes: 4096,
  labelCharacters: 256,
  payloadBytes: 8192,
} as const
export const REMOTE_CONNECT_PORT = { min: 1, max: 65535, default: 22 } as const
export const SSH_CONFIG_PORT = 0
const REMOTE_RECENT_SCHEME = 'remote:'
export const REMOTE_CONNECT_MESSAGE_PREFIX = 'remote-connect:'
const REMOTE_DISCONNECT_MESSAGE_PREFIX = 'remote-disconnect:'
const REMOTE_RECENT_PARAMETERS = { user: 'user', port: 'port', label: 'label' } as const
const REMOTE_RECENT_AUTHORITY_SEPARATOR = '//'
const REMOTE_RECENT_QUERY_PREFIX = `?${REMOTE_RECENT_PARAMETERS.user}=`
const REMOTE_RECENT_PORT_SEPARATOR = `&${REMOTE_RECENT_PARAMETERS.port}=`
const REMOTE_RECENT_LABEL_SEPARATOR = `&${REMOTE_RECENT_PARAMETERS.label}=`
const UTF8_MAX_BYTES_PER_CHARACTER = 4
const PERCENT_ENCODED_BYTE_LENGTH = 3
const REMOTE_RECENT_LABEL_MAX_BYTES = REMOTE_CONNECT_LIMITS.labelCharacters
  * UTF8_MAX_BYTES_PER_CHARACTER * PERCENT_ENCODED_BYTE_LENGTH ** 2
export const REMOTE_RECENT_URI_MAX_BYTES = REMOTE_CONNECT_LIMITS.pathBytes
  + REMOTE_RECENT_SCHEME.length + REMOTE_RECENT_AUTHORITY_SEPARATOR.length
  + REMOTE_CONNECT_LIMITS.hostBytes + REMOTE_RECENT_QUERY_PREFIX.length
  + REMOTE_CONNECT_LIMITS.userBytes + REMOTE_RECENT_PORT_SEPARATOR.length
  + String(REMOTE_CONNECT_PORT.max).length + REMOTE_RECENT_LABEL_SEPARATOR.length
  + REMOTE_RECENT_LABEL_MAX_BYTES
const REMOTE_SESSION_AUTHORITY = /^([1-9][0-9]*)-([^/]+)$/
const REMOTE_SESSION_IDENTIFIER = /^[A-Za-z0-9_-]+$/
const REMOTE_SESSION_GRANT = /^\/[A-Za-z0-9_-]+$/
const REMOTE_SESSION_IDENTIFIER_MIN = 16
const REMOTE_SESSION_IDENTIFIER_MAX = 128

export function remoteDisconnectMessageKey(endpoint: string): string {
  return `${REMOTE_DISCONNECT_MESSAGE_PREFIX}${endpoint}`
}

function isRemoteSessionUri(host: string, path: string): boolean {
  const match = REMOTE_SESSION_AUTHORITY.exec(host)
  if (match === null) return false
  const length = Number(match[1])
  const suffix = match[2]
  const incarnation = suffix?.slice(length + 1) ?? ''
  const grant = path.slice(1)
  return suffix !== undefined && Number.isSafeInteger(length)
    && length >= REMOTE_SESSION_IDENTIFIER_MIN && length <= REMOTE_SESSION_IDENTIFIER_MAX
    && REMOTE_SESSION_IDENTIFIER.test(suffix.slice(0, length))
    && suffix[length] === '-' && REMOTE_SESSION_IDENTIFIER.test(incarnation)
    && incarnation.length >= REMOTE_SESSION_IDENTIFIER_MIN && incarnation.length <= REMOTE_SESSION_IDENTIFIER_MAX
    && REMOTE_SESSION_GRANT.test(path)
    && grant.length >= REMOTE_SESSION_IDENTIFIER_MIN && grant.length <= REMOTE_SESSION_IDENTIFIER_MAX
}

export function isOpaqueRemoteRepositoryUri(uri: string): boolean {
  const prefix = `${REMOTE_RECENT_SCHEME}${REMOTE_RECENT_AUTHORITY_SEPARATOR}`
  if (!uri.startsWith(prefix)) return false
  const pathStart = uri.indexOf('/', prefix.length)
  return pathStart >= 0 && isRemoteSessionUri(uri.slice(prefix.length, pathStart), uri.slice(pathStart))
}

export interface RemoteRecentConnection {
  host: string
  user: string
  port: number
  path: string
  label: string
}

export function remoteRecentRepositoryUri(connection: RemoteRecentConnection): string {
  const parameters = new URLSearchParams()
  parameters.set(REMOTE_RECENT_PARAMETERS.user, connection.user)
  parameters.set(REMOTE_RECENT_PARAMETERS.port, String(connection.port))
  parameters.set(REMOTE_RECENT_PARAMETERS.label, encodeURIComponent(connection.label))
  return `${REMOTE_RECENT_SCHEME}${REMOTE_RECENT_AUTHORITY_SEPARATOR}${connection.host}${connection.path}?${parameters}`
}

export function parseRemoteRecentRepositoryUri(path: string): RemoteRecentConnection | null {
  const prefix = `${REMOTE_RECENT_SCHEME}${REMOTE_RECENT_AUTHORITY_SEPARATOR}`
  if (!path.startsWith(prefix)) return null
  const pathStart = path.indexOf('/', prefix.length)
  if (pathStart < 0) return null
  const authority = path.slice(prefix.length, pathStart)
  const queryStart = path.indexOf('?', pathStart)
  const repositoryPath = path.slice(pathStart, queryStart < 0 ? path.length : queryStart)
  if (!isRemoteRepositoryPath(repositoryPath)) return null
  if (queryStart < 0) {
    const match = /^([^:]+)(?::([0-9]+))?$/.exec(authority)
    if (match === null) return null
    const host = match[1]
    if (host === undefined || !isRemoteSshLabel(host, REMOTE_CONNECT_LIMITS.hostBytes)
      || isRemoteSessionUri(host, repositoryPath)) return null
    const port = match[2] === undefined ? SSH_CONFIG_PORT : Number(match[2])
    const label = deriveRemoteRepositoryLabel(repositoryPath)
    if (match[2] !== undefined && !isRemotePort(port) || !isRemoteProtocolText(label)) return null
    return { host, user: '', port, path: repositoryPath, label }
  }
  if (!isRemoteSshLabel(authority, REMOTE_CONNECT_LIMITS.hostBytes)) return null
  const parameters = new URLSearchParams(path.slice(queryStart + 1))
  const user = parameters.get(REMOTE_RECENT_PARAMETERS.user)
  const portText = parameters.get(REMOTE_RECENT_PARAMETERS.port)
  const encodedLabel = parameters.get(REMOTE_RECENT_PARAMETERS.label)
  let label: string | null = null
  try { label = encodedLabel === null ? null : decodeURIComponent(encodedLabel) }
  catch { return null }
  const port = portText === null ? NaN : Number(portText)
  if (parameters.size !== Object.keys(REMOTE_RECENT_PARAMETERS).length
    || user === null || user.length > 0 && !isRemoteSshLabel(user, REMOTE_CONNECT_LIMITS.userBytes)
    || portText === null || !/^(0|[1-9][0-9]*)$/.test(portText)
    || port !== SSH_CONFIG_PORT && !isRemotePort(port)
    || label === null || !isRemoteProtocolText(label)) return null
  const connection = { host: authority, user, port, path: repositoryPath, label }
  return remoteRecentRepositoryUri(connection) === path ? connection : null
}

export function remoteRecentRepositoryKey(path: string): string | null {
  const connection = parseRemoteRecentRepositoryUri(path)
  return connection === null ? null
    : JSON.stringify([connection.host, connection.user, connection.port, connection.path])
}
// see NGG-272
export const SSH_HOST_FILTER_MIN_COUNT = 6
export const REMOTE_DIRECTORY_HOME = '~'
// see NGG-273
export const REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS = 250

const SSH_LABEL_PATTERN = /^[A-Za-z0-9._-]+$/
const SAFE_PATH_PATTERN = /^[A-Za-z0-9/._-]+$/
// see NGG-244
const C0_CONTROL_MAX = 0x1f
const DELETE_CHARACTER = 0x7f
const C1_CONTROL_MIN = 0x80
const C1_CONTROL_MAX = 0x9f
const BIDI_OVERRIDE_MIN = 0x202a
const BIDI_OVERRIDE_MAX = 0x202e
const BIDI_ISOLATE_MIN = 0x2066
const BIDI_ISOLATE_MAX = 0x2069
const UNICODE_SURROGATE_MIN = 0xd800
const UNICODE_SURROGATE_MAX = 0xdfff

function isControlOrBidiCodePoint(codePoint: number): boolean {
  if (codePoint <= C0_CONTROL_MAX || codePoint === DELETE_CHARACTER) return true
  if (codePoint >= C1_CONTROL_MIN && codePoint <= C1_CONTROL_MAX) return true
  if (codePoint >= BIDI_OVERRIDE_MIN && codePoint <= BIDI_OVERRIDE_MAX) return true
  return codePoint >= BIDI_ISOLATE_MIN && codePoint <= BIDI_ISOLATE_MAX
}

function byteLength(value: string): number {
  return new TextEncoder().encode(value).length
}

export function isRemoteSshLabel(value: string, maxBytes: number): boolean {
  return value.length > 0 && byteLength(value) <= maxBytes
    && !value.startsWith('-') && SSH_LABEL_PATTERN.test(value)
}

export function isRemoteRepositoryPath(value: string): boolean {
  if (!value.startsWith('/') || value.length <= 1) return false
  if (byteLength(value) > REMOTE_CONNECT_LIMITS.pathBytes) return false
  if (!SAFE_PATH_PATTERN.test(value)) return false
  return value.slice(1).split('/').every(segment => segment.length > 0 && segment !== '.' && segment !== '..')
}

export function isRemoteProtocolText(value: string): boolean {
  const codePoints = [...value]
  if (codePoints.length === 0 || codePoints.length > REMOTE_CONNECT_LIMITS.labelCharacters) return false
  return codePoints.every((character) => {
    const codePoint = character.codePointAt(0)
    return typeof codePoint === 'number' && !isControlOrBidiCodePoint(codePoint)
      && (codePoint < UNICODE_SURROGATE_MIN || codePoint > UNICODE_SURROGATE_MAX)
  })
}

export function isRemotePort(value: number): boolean {
  return Number.isInteger(value) && value >= REMOTE_CONNECT_PORT.min && value <= REMOTE_CONNECT_PORT.max
}

// see NGG-273
export function isBrowsableRemotePath(value: string): boolean {
  return value === REMOTE_DIRECTORY_HOME || value.startsWith('/') || value.startsWith(`${REMOTE_DIRECTORY_HOME}/`)
}

export interface RemoteDirectorySplit {
  parent: string
  prefix: string
}

export function splitRemoteDirectoryPath(value: string): RemoteDirectorySplit | null {
  if (!isBrowsableRemotePath(value)) return null
  if (value === REMOTE_DIRECTORY_HOME) return { parent: REMOTE_DIRECTORY_HOME, prefix: '' }
  if (value.endsWith('/')) {
    const trimmed = value.slice(0, -1)
    return { parent: trimmed.length === 0 ? '/' : trimmed, prefix: '' }
  }
  const lastSlash = value.lastIndexOf('/')
  if (lastSlash < 0) return null
  return { parent: lastSlash === 0 ? '/' : value.slice(0, lastSlash), prefix: value.slice(lastSlash + 1) }
}

export function joinRemoteDirectoryChild(resolvedParentPath: string, name: string): string {
  return resolvedParentPath === '/' ? `/${name}` : `${resolvedParentPath}/${name}`
}

export function parentOfRemoteDirectoryPath(resolvedPath: string): string {
  if (resolvedPath === '/') return '/'
  const lastSlash = resolvedPath.lastIndexOf('/')
  return lastSlash <= 0 ? '/' : resolvedPath.slice(0, lastSlash)
}

const BARE_REPOSITORY_SUFFIX = '.git'

// see NGG-273, NGG-244
export function deriveRemoteRepositoryLabel(path: string): string {
  const withoutTrailingSlashes = path.replace(/\/+$/, '')
  if (withoutTrailingSlashes.length === 0 || withoutTrailingSlashes === REMOTE_DIRECTORY_HOME) return ''
  const lastSlash = withoutTrailingSlashes.lastIndexOf('/')
  const rawSegment = lastSlash < 0 ? withoutTrailingSlashes : withoutTrailingSlashes.slice(lastSlash + 1)
  const segment = rawSegment.trim()
  if (segment.length === 0) return ''
  const withoutBareSuffix = segment.endsWith(BARE_REPOSITORY_SUFFIX)
    ? segment.slice(0, -BARE_REPOSITORY_SUFFIX.length)
    : segment
  if (withoutBareSuffix.length === 0) return ''
  const codePoints = [...withoutBareSuffix]
  return codePoints.length > REMOTE_CONNECT_LIMITS.labelCharacters
    ? codePoints.slice(0, REMOTE_CONNECT_LIMITS.labelCharacters).join('')
    : withoutBareSuffix
}

// see NGG-272
const SSH_HOST_DISPLAY_MAX_CHARACTERS = 120

function boundedDisplayText(value: string): string {
  return value.length > SSH_HOST_DISPLAY_MAX_CHARACTERS ? `${value.slice(0, SSH_HOST_DISPLAY_MAX_CHARACTERS)}…` : value
}

export function resolvedSshConfigHost(host: SshConfigHost): string {
  return host.hostname ?? host.alias
}

export function describeSshConfigHost(host: SshConfigHost): string {
  const target = resolvedSshConfigHost(host)
  const userPrefix = host.user !== null && host.user.length > 0 ? `${host.user}@` : ''
  const portSuffix = host.port !== null && host.port !== REMOTE_CONNECT_PORT.default ? `:${host.port}` : ''
  return boundedDisplayText(`${userPrefix}${target}${portSuffix}`)
}

export const REMOTE_CONNECT_COPY = {
  trigger: 'Remote',
  triggerLabel: 'Connect to a remote host',
  dialogTitle: 'Connect to a remote host',
  host: 'Host',
  hostPlaceholder: 'box-96core',
  user: 'User',
  userPlaceholder: 'optional',
  port: 'Port',
  portPlaceholder: 'From SSH config (default 22)',
  path: 'Repository path',
  pathPlaceholder: '/home/user/project',
  label: 'Label',
  labelPlaceholder: 'Repository name',
  connect: 'Connect',
  connecting: 'Connecting...',
  cancel: 'Cancel',
  hostInvalid: 'Host must be 1-253 bytes: letters, digits, ".", "_", "-", and must not start with "-".',
  userInvalid: 'User must be 1-64 bytes: letters, digits, ".", "_", "-", and must not start with "-".',
  pathInvalid: 'Repository path must be an absolute path under 4096 bytes with no "." or ".." segments.',
  labelInvalid: 'Label must be 1-256 characters with no control characters.',
  portInvalid: 'Port must be between 1 and 65535.',
  payloadTooLarge: 'The connection request is too large to send.',
  registrationFailed: 'Could not prepare this window for a remote connection.',
  connectFailed: 'Could not connect to the remote host.',
  stagingResources: 'Staging GitVane on the remote host',
  stagingUntracked: 'Could not follow the remote staging progress.',
  stagingCancelFailed: 'Could not cancel the remote staging.',
  stagingJobMissing: 'The remote staging job is unknown, so it cannot be cancelled.',
  catalogEmpty: 'No repositories were found. Enter a repository path below and connect again.',
  notificationsUnavailable: 'Remote connection notifications unavailable.',
  // see NGG-273
  unavailableHint: 'A pre-connect latency check is not available yet; Connect is the only connectivity test.',
  hostsHeading: 'Configured hosts',
  hostsTask: 'Reading SSH config hosts',
  hostsIdentity: 'ssh-config-hosts',
  hostsEmpty: 'No hosts are configured in ~/.ssh/config yet.',
  hostsReadFailed: 'Could not read your SSH config.',
  hostsNoMatch: 'No hosts match your search.',
  hostsIncludeHint: 'Hosts pulled in through an Include directive may not be listed here. Use manual entry if yours is missing.',
  hostSearchLabel: 'Filter hosts',
  hostSearchPlaceholder: 'Filter by alias or hostname',
  retry: 'Retry',
  manualEntryLink: 'Enter a host manually',
  manualEntryHeading: 'Manual connection',
  repositoryDetailsHeading: 'Repository details',
  changeHost: 'Change host',
  backToHosts: 'Back to host list',
  pathBrowse: 'Browse…',
  pathBrowseLabel: 'Browse the remote filesystem for a repository path',
  pickerUpLabel: 'Go to the parent directory',
  pickerEmpty: 'This directory has no subdirectories.',
  pickerTruncated: 'Only the first entries are shown; narrow the path to see more.',
  pickerRepositoryBadge: 'Git repository',
  pickerTask: 'Listing remote directory',
  pickerFailurePrefix: 'Could not list this directory:',
  pickerFailureFallback: 'The request failed.',
  pickerHiddenEntriesHint: 'Files and symlinks are not shown here — type the exact path if you need one.',
  // see NGG-277
  reviewApproval: 'Review & approve…',
} as const

export function remoteDirectoryCurrentPathLabel(path: string | null): string {
  return path === null ? 'Not connected yet' : `Directory contents of ${path}`
}

// see NGG-2210
export const REMOTE_DAEMON_REBUILD_HINT = import.meta.env.DEV
  ? 'Rebuild it with `make build-daemon`.'
  : 'Update GitVane to get a matching one.'

// see NGG-2210
export const REMOTE_CONNECT_ARTIFACT_INCOMPATIBLE_COPY = {
  generic: `The bundled remote daemon is incompatible with this build of GitVane. ${REMOTE_DAEMON_REBUILD_HINT}`,
  rejected: (target: string): string =>
    `The bundled remote daemon for ${target} failed verification and cannot be used. ${REMOTE_DAEMON_REBUILD_HINT}`,
  protocolMismatch: (target: string, foundProtocol: number, expectedProtocol: number): string =>
    `The bundled remote daemon for ${target} is from an older build (protocol ${foundProtocol}, expected ${expectedProtocol}). ${REMOTE_DAEMON_REBUILD_HINT}`,
} as const

export const REMOTE_CONNECT_FAILURE_COPY: Record<RemoteConnectFailureCode, string> = {
  invalidIntent: 'The connection details were rejected by the host.',
  inputTooLarge: 'The connection request was too large.',
  unsupportedHost: "GitVane could not verify this host's platform details or find a matching remote daemon in this build. Supported hosts are 64-bit Linux (x86_64 or arm64) and arm64 macOS.",
  appArmorProfileUnavailable: 'The remote host cannot launch GitVane under the required gitvane AppArmor profile. Load the profile and install aa-exec.',
  resourceDirectoryUnavailable: 'The remote host cannot use /usr/lib/GitVane or /usr/lib/GitVane/sidecars. Install the packaged GitVane resources in root-owned directories without symbolic links or group or other write access.',
  // see NGG-277
  consentMissing: 'This host needs your approval before GitVane can deploy its remote daemon to it.',
  consentArtifactUnapproved: 'Your earlier approval for this host was for a different GitVane daemon build, so it no longer covers this one.',
  consentUnreadable: 'The recorded approval for this host could not be read.',
  invalidSshPort: 'SSH reported an invalid destination port for this host.',
  artifactRejected: 'The remote daemon artifact was rejected.',
  // see NGG-269
  artifactUnavailable: import.meta.env.DEV
    ? "This build of GitVane has no remote daemon binary, so it can't deploy to a remote host. Run `make build-daemon` to build one for local development."
    : "This build of GitVane has no remote daemon binary, so it can't deploy to a remote host.",
  artifactIncompatible: REMOTE_CONNECT_ARTIFACT_INCOMPATIBLE_COPY.generic,
  resourceBundleUnavailable: 'The guest resource bundle is missing, so contained tasks cannot run on this host.',
  resourceBundleFailedVerification: 'The guest resource bundle failed verification. Contained tasks are blocked on this host.',
  preparationFailed: 'Preparing the remote daemon failed.',
  tunnelFailed: 'Could not open a tunnel to the host.',
  protocolFailed: 'The remote protocol handshake failed.',
  protocolVersionMismatch: 'The remote protocol versions do not match.',
  versionMismatch: 'The remote daemon version does not match this client.',
  invalidCatalog: 'The remote host returned an invalid repository catalog.',
  invalidEvent: 'The remote host sent an invalid event.',
  ioFailed: 'A network error occurred while connecting.',
  timedOut: 'Connecting to the host timed out.',
  outputTooLarge: 'The remote host sent an unexpectedly large response.',
  processExited: 'The remote connection process exited unexpectedly.',
  hostKeyChanged: 'The SSH host key changed. Verify the host fingerprint with your administrator, then update your known_hosts entry before connecting again.',
  hostKeyUnverified: 'The SSH host key could not be verified. Verify the host fingerprint before connecting again.',
  authenticationRefused: 'SSH authentication was refused. Check your account and SSH key access.',
  hostUnreachable: 'The SSH host could not be reached. Check the hostname and network connection.',
  cancelled: 'The connection attempt was cancelled.',
  supervisorStopped: 'The connection supervisor stopped unexpectedly.',
  cleanupRetentionLimitReached: 'The remote process could not be stopped within the cleanup limit.',
  cleanupFailed: 'Disconnecting did not clean up completely.',
}

// see NGG-62
export const REMOTE_CONNECT_FAILURE_FALLBACK_COPY = (code: string): string => `Connecting failed (${code}).`

export function remoteConnectFailureMessage(code: string): string {
  const known = (REMOTE_CONNECT_FAILURE_COPY as Record<string, string | undefined>)[code]
  return known ?? REMOTE_CONNECT_FAILURE_FALLBACK_COPY(code)
}

const MILLIS_PER_SECOND = 1000
type RemoteConnectFailurePhaseKey = NonNullable<RemoteConnectFailure['phase']>
// see NGG-2227
export const REMOTE_CONNECT_PHASE_COPY: Record<RemoteConnectFailurePhaseKey, string> = {
  capability: 'probe',
  upload: 'staging',
  preparation: 'bootstrap',
  launch: 'launch',
  tunnel: 'tunnel',
  authentication: 'handshake',
  catalog: 'catalog',
  shutdown: 'shutdown',
}
export const REMOTE_CONNECT_DURATION_COPY = (milliseconds: number): string =>
  milliseconds < MILLIS_PER_SECOND
    ? `${milliseconds} ms`
    : `${Math.round(milliseconds / MILLIS_PER_SECOND)} s`
export const REMOTE_CONNECT_DIAGNOSTIC_COPY = {
  timedOut: (host: string, phase: string): string =>
    `Connecting to ${host} timed out during the ${phase} phase.`,
  failedAt: (message: string, host: string, phase: string): string =>
    `${message} (${host}, ${phase} phase)`,
  elapsed: (elapsed: string): string => `Elapsed: ${elapsed}.`,
  failedOn: (message: string, host: string): string => `${message} (${host})`,
  cleanupPath: (path: string): string => `Leftover staging path: ${path}`,
  detailSeparator: ' ',
} as const

export function remoteConnectFailurePrimaryMessage(failure: RemoteConnectFailure): string {
  if (failure.code === 'protocolVersionMismatch' && failure.serverVersion != null && failure.clientVersion != null) {
    return REMOTE_CONNECT_VERSION_MISMATCH_COPY(failure.serverVersion, failure.clientVersion)
  }
  if (failure.code === 'artifactIncompatible' && failure.artifactTarget != null) {
    return failure.serverVersion != null && failure.clientVersion != null
      ? REMOTE_CONNECT_ARTIFACT_INCOMPATIBLE_COPY.protocolMismatch(failure.artifactTarget, failure.serverVersion, failure.clientVersion)
      : REMOTE_CONNECT_ARTIFACT_INCOMPATIBLE_COPY.rejected(failure.artifactTarget)
  }
  return remoteConnectFailureMessage(failure.code)
}

export function remoteConnectFailureDetails(failure: RemoteConnectFailure): string {
  const message = remoteConnectFailurePrimaryMessage(failure)
  if (failure.host == null) return message
  if (failure.phase == null || failure.elapsedMs == null) {
    return REMOTE_CONNECT_DIAGNOSTIC_COPY.failedOn(message, failure.host)
  }
  const phase = REMOTE_CONNECT_PHASE_COPY[failure.phase]
  return failure.code === 'timedOut'
    ? REMOTE_CONNECT_DIAGNOSTIC_COPY.timedOut(failure.host, phase)
    : REMOTE_CONNECT_DIAGNOSTIC_COPY.failedAt(message, failure.host, phase)
}
export function remoteConnectFailureElapsedDetail(failure: RemoteConnectFailure): string | null {
  if (failure.host == null || failure.phase == null || failure.elapsedMs == null) return null
  return REMOTE_CONNECT_DIAGNOSTIC_COPY.elapsed(REMOTE_CONNECT_DURATION_COPY(failure.elapsedMs))
}
export function remoteConnectFailureDetail(failure: RemoteConnectFailure): string | null {
  const parts = [remoteConnectFailureElapsedDetail(failure), remoteConnectFailureCleanupDetail(failure)]
    .filter((part): part is string => part !== null)
  return parts.length === 0 ? null : parts.join(REMOTE_CONNECT_DIAGNOSTIC_COPY.detailSeparator)
}
export function remoteConnectFailureCleanupDetail(failure: RemoteConnectFailure): string | null {
  if (failure.cleanupCode === null && failure.stagingPath === null) return null
  const cleanup = failure.cleanupCode === null
    ? REMOTE_CONNECT_FAILURE_COPY.cleanupFailed
    : `${REMOTE_CONNECT_FAILURE_COPY.cleanupFailed} ${remoteConnectFailureMessage(failure.cleanupCode)}`
  return failure.stagingPath === null
    ? cleanup
    : `${cleanup} ${REMOTE_CONNECT_DIAGNOSTIC_COPY.cleanupPath(failure.stagingPath)}`
}

export const REMOTE_CONNECT_VERSION_MISMATCH_COPY = (serverVersion: number, clientVersion: number): string =>
  `The remote host uses protocol version ${serverVersion}; this client uses version ${clientVersion}. Update GitVane or the remote daemon.`

// see NGG-244, NGG-264
export type RemoteConnectionPresentationKey = 'connected' | 'syncing' | 'reconnecting' | 'disconnected'

export const REMOTE_CONNECTION_PRESENTATION_COPY: Record<RemoteConnectionPresentationKey, string> = {
  connected: 'Connected',
  syncing: 'Syncing',
  reconnecting: 'Reconnecting',
  disconnected: 'Disconnected',
}

export const REMOTE_CONNECTION_TONES: Record<RemoteConnectionPresentationKey, StatusTone> = {
  connected: 'success',
  syncing: 'warning',
  reconnecting: 'warning',
  disconnected: 'danger',
}

export const REMOTE_DISCONNECT_COPY = {
  transportLost: (host: string) => `Lost connection to ${host}. Data already loaded is kept - start a new connection to resume.`,
  requested: (host: string) => `Disconnected from ${host}. Data already loaded is kept.`,
  connectAgain: 'Connect again',
} as const

export const REMOTE_LOSS_SIDE_COPY: Record<RemoteLossSide, string> = {
  tunnelSsh: 'Tunnel ssh process',
  launcherSsh: 'Launcher ssh process',
  daemon: 'Remote daemon',
  webSocket: 'WebSocket transport',
}

export const REMOTE_LOSS_LIMIT_COPY: Record<RemoteLossLimit, string> = {
  pongTimeout: 'Heartbeat pong timed out',
  invalidationSize: 'Invalidation frame exceeded its size limit',
  frameSize: 'Frame exceeded its size limit',
  queueOverflow: 'Delivery queue overflowed',
  peerClosed: 'Peer closed the connection',
}

export const REMOTE_LOSS_DETAILS_COPY = {
  side: 'Side',
  limit: 'Limit',
  exitCode: 'Exit status',
  tunnelStderr: 'Tunnel ssh stderr',
  launcherStderr: 'Launcher ssh stderr',
  truncated: '(earlier output truncated)',
} as const

export const WORKSPACE_TAB_REMOTE_FALLBACK_HOST = 'Remote host'
