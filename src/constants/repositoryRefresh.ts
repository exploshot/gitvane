import { MILLISECONDS_PER_SECOND } from '@/constants/time'
export { isRepositoryChangeCode } from '@/utils/transientErrors'
export const REPOSITORY_REFRESH = {
  intervalMs: 15_000,
  reconciliationMs: 60_000,
  watchRetryInitialMs: 1_000,
  watchRetryMaxMs: 15_000,
  watchRetryMultiplier: 2,
  identityRetryAttempts: 6,
  refBurstSettleMs: 150,
  tokenPattern: /^[a-f0-9]{40}$/,
} as const

export const TRANSIENT_READ_RETRY = { attempts: 3, initialDelayMs: 10, multiplier: 2, waitDelayMs: 250 } as const
export const READ_LANE = {
  interactive: 'interactive',
  background: 'background',
} as const

export type ReadLane = (typeof READ_LANE)[keyof typeof READ_LANE]


export const REPOSITORY_WATCH_COPY = {
  polling: repositoryPollingMessage(REPOSITORY_REFRESH.intervalMs),
  starting: 'Starting native change notifications…',
  active: 'Native change notifications active; periodic reconciliation enabled.',
  invalidSubscription: 'Invalid native watcher subscription.',
  mismatchedSubscription: 'Native watcher subscription does not match the repository.',
  invalidEvent: 'Invalid native watcher event.',
  unavailable: 'The repository path can no longer be opened.',
  subject: 'Change notifications',
} as const

export function repositoryPollingMessage(intervalMs: number): string {
  return `Native change notifications unavailable; checking for changes every ${intervalMs / MILLISECONDS_PER_SECOND} seconds.`
}

export const REPOSITORY_UNAVAILABLE_REASON_COPY = {
  missing: 'The repository directory is missing.',
  invalidRepository: 'The path is no longer a valid repository.',
  permissionDenied: 'Permission to open the repository was denied.',
  identityChanged: 'Repository changed at this path. Reopen it to grant access.',
  remoteSessionExpired: 'The remote session ended. Reconnect to identify this repository.',
  remoteHostUnreachable: 'The remote host cannot be reached. Reconnect to resume.',
} as const

export function isRepositoryChangeToken(value: unknown): value is string {
  return typeof value === 'string' && REPOSITORY_REFRESH.tokenPattern.test(value)
}
export const REFRESH_COPY = {
  failed: 'Automatic refresh failed. The displayed repository state may be out of date.',
  invalid: 'The application returned an invalid repository change token.',
  changedDuringCapture: 'The repository changed while refreshing.',
  invalidStackRevision: 'The application returned an invalid stack revision.',
  retry: 'Retry refresh',
} as const

export const REPOSITORY_SETTINGS_TASK_IDENTITY = {
  read: 'repository-settings-read',
  structuralMerge: 'structural-merge-setting',
  osSandboxAgents: 'os-sandbox-setting',
} as const

export const REPOSITORY_SESSION_ERROR_CODE = 'repository_not_in_session'
export const REPOSITORY_PATH_UNAVAILABLE_ERROR_CODE = 'repository_path_unavailable'
export const REMOTE_SESSION_UNAVAILABLE_ERROR_CODE = 'remote_connect'


export const REPOSITORY_LOSS_ERROR_CODES: ReadonlySet<string> = new Set([
  'repository_not_found', REPOSITORY_PATH_UNAVAILABLE_ERROR_CODE,
])

export const REPOSITORY_GONE_ERROR_CODES: ReadonlySet<string> = new Set([
  'repository_not_found', REPOSITORY_PATH_UNAVAILABLE_ERROR_CODE,
])

export const REMOTE_SESSION_ERROR_CODES: ReadonlySet<string> = new Set([
  'remote_peer_closed', 'remote_session_unavailable',
])

export const WORKTREE_MISSING_ERROR_CODES: ReadonlySet<string> = new Set([
  'worktree_not_a_working_tree', REPOSITORY_PATH_UNAVAILABLE_ERROR_CODE, 'repository_not_found',
])

export const REPOSITORY_UNAVAILABLE_ERROR_CODES: ReadonlySet<string> = new Set([
  ...REPOSITORY_LOSS_ERROR_CODES, REPOSITORY_SESSION_ERROR_CODE,
  REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, ...REMOTE_SESSION_ERROR_CODES,
  'agent_environment_repository_unavailable',
  'worktree_not_a_working_tree', 'transport_repository_not_found', 'repository_endpoint_unsupported',
])

export function isRepositoryUnavailableCode(code: string): boolean {
  return REPOSITORY_UNAVAILABLE_ERROR_CODES.has(code)
}
