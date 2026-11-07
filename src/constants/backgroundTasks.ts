import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { CREDENTIAL_STORE_COPY } from '@/constants/credentialStore'
import { UI_LOCALE } from '@/constants/locale'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'

export type BackgroundTaskKind =
  | 'refresh' | 'diff' | 'fetch' | 'pull' | 'push' | 'indexing'
  | 'localPullRequests' | 'issues' | 'pr-sync' | 'agentRuns' | 'flows'
  | 'pr-load' | 'pr-files' | 'pr-comments' | 'pr-checks' | 'pr-approvals'
  | 'review-analysis' | 'review-analysis-page' | 'review-file-diff'
  | 'preview'
  | 'workspace-restore' | 'component-progress'
  | 'repository-load' | 'repository-status'
  | 'history-search' | 'worktree-prune'
  | 'history-purge'
  | 'agent-mailbox-refresh'
  | 'stack-submission-preview'
  | 'branch-integration-page'
  | 'clone'
  | 'user-layer'
  | 'guest-layer'
  | 'credential-approval'
  | 'credential-busy'
  | 'issue-tracker-mutation'
  | 'remote-resource-staging'

export const BACKGROUND_TASK_REVEAL_MS = 400
export const BACKGROUND_TASK_JOB_POLL_MS = 40
export const BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS = 4
export const BACKGROUND_TASK_JOB_FAILED_CODE = 'job_failed'
export const BACKGROUND_TASK_JOB_NOT_FOUND_CODE = 'job_not_found'
export const BACKGROUND_TASK_JOB_NOT_FOUND_STREAK_LIMITS: Partial<Record<BackgroundTaskKind, number>> = {
  'remote-resource-staging': 25,
}
export const BACKGROUND_TASK_UNSCHEDULED_PHASE = 'running' as const
export const BACKGROUND_TASK_ANNOUNCE_MS = 2_000
export const BACKGROUND_TASK_DEADLINE_MS = 240 * MILLISECONDS_PER_SECOND
export const BACKGROUND_TASK_EXPIRY_CANCEL_REASON = 'requestedByUser' as const
export const BACKGROUND_TASK_CREDENTIAL_DEADLINE_MS = 120 * MILLISECONDS_PER_SECOND
export const BACKGROUND_TASK_UNBOUNDED_KINDS: readonly BackgroundTaskKind[] = [
  'fetch', 'pull', 'push', 'indexing', 'flows', 'review-analysis', 'review-analysis-page', 'preview',
  'workspace-restore', 'history-purge', 'agent-mailbox-refresh', 'clone', 'user-layer', 'guest-layer',
  'issue-tracker-mutation', 'remote-resource-staging',
]
export const BACKGROUND_TASK_ELAPSED_TICK_MS = 1_000
export const BACKGROUND_TASK_TERMINAL_LIMIT = 5
export const BACKGROUND_TASK_PERCENT = 100
export const BACKGROUND_HISTORY_PROGRESS_EVENT = 'history-index-progress'
export const BACKGROUND_INDEXING_PHASE_COUNT = 2

const SECONDS_PER_MINUTE = 60
const SECOND_DIGITS = 2
const QUEUED_LABEL = 'Queued'

function taskLabel(kind: BackgroundTaskKind, subject: string | null): string {
  switch (kind) {
    case 'refresh': return 'Refreshing repository'
    case 'diff': return 'Refreshing diff'
    case 'fetch': return subject === null ? 'Fetching' : `Fetching ${subject}`
    case 'pull': return subject === null ? 'Pulling' : `Pulling ${subject}`
    case 'push': return subject === null ? 'Pushing' : `Pushing to ${subject}`
    case 'indexing': return 'Indexing history'
    case 'credential-approval': return 'Waiting for keychain approval'
    case 'credential-busy': return subject ?? CREDENTIAL_STORE_COPY.busy
    case 'issue-tracker-mutation': return subject === null ? 'Waiting to update issue tracker' : `Waiting to update issue tracker ${subject}`
    case 'history-search': return 'Searching code history'
    case 'worktree-prune': return 'Pruning stale worktrees'
    case 'history-purge': return 'Purging history'
    case 'agent-mailbox-refresh': return 'Refreshing agent mailboxes'
    case 'stack-submission-preview': return subject === null
      ? 'Building stack submission preview' : `Building submission preview for ${subject}`
    case 'branch-integration-page': return 'Loading branch integration commits'
    case 'clone': return subject === null ? 'Cloning repository' : `Cloning ${subject}`
    case 'user-layer': return subject ?? 'User guest layers'
    case 'guest-layer': return subject ?? 'Managing guest images'
    case 'localPullRequests': return 'Loading local pull requests'
    case 'pr-sync': return subject === null ? 'Syncing pull requests' : `Syncing pull requests for ${subject}`
    case 'agentRuns': return 'Loading agent runs'
    case 'flows': return subject === null ? 'Executing flow' : `Executing ${subject}`
    case 'issues': return subject === null ? 'Loading issues' : `Loading issues for ${subject}`
    case 'pr-load': return 'Refreshing pull request'
    case 'pr-files': return 'Loading pull request files'
    case 'pr-comments': return 'Loading pull request comments'
    case 'pr-checks': return 'Loading pull request checks'
    case 'pr-approvals': return 'Loading pull request approvals'
    case 'review-analysis': return 'Analyzing pull request'
    case 'review-analysis-page': return 'Loading review stack'
    case 'review-file-diff': return subject === null ? 'Loading review file diff' : `Loading diff for ${subject}`
    case 'preview': return 'Preparing preview'
    case 'workspace-restore': return 'Restoring workspace view'
    case 'repository-load': return 'Loading repository'
    case 'repository-status': return 'Scanning repository status'
    case 'component-progress': return subject ?? 'Working'
    case 'remote-resource-staging': return subject ?? REMOTE_CONNECT_COPY.stagingResources
  }
}

function formatElapsed(milliseconds: number): string {
  const seconds = Math.max(0, Math.floor(milliseconds / MILLISECONDS_PER_SECOND))
  const minutes = Math.floor(seconds / SECONDS_PER_MINUTE)
  const remainder = seconds % SECONDS_PER_MINUTE
  return minutes === 0 ? `${seconds}s` : `${minutes}m ${String(remainder).padStart(SECOND_DIGITS, '0')}s`
}

export const BACKGROUND_TASK_COPY = {
  label: taskLabel,
  more: (count: number) => `+${count}`,
  failureCount: (count: number) => `${count} failed`,
  trigger: 'Background tasks',
  heading: 'Background tasks',
  running: 'Running',
  queued: QUEUED_LABEL,
  failures: 'Recent failures',
  outcomes: 'Recent outcomes',
  finished: 'Finished',
  finishedAnnouncement: 'Background tasks finished',
  cancelled: 'Cancelled',
  failed: 'Failed',
  idle: 'No background tasks',
  cancel: 'Cancel',
  cancelling: 'Cancelling…',
  retry: 'Retry',
  retryElsewhere: 'Switch to this repository and wait for running commands to finish to retry.',
  dismiss: 'Dismiss',
  unknownFailure: 'The background task failed.',
  deadlineExceeded: (label: string) => `${label} made no progress in time. Retry it.`,
  jobLost: (label: string) => `${label} stopped reporting progress before it finished. Retry it.`,
  deadlineCancelled: (label: string) => `${label} made no progress in time and cancellation was requested. Retry it.`,
  credentialDeadlineExceeded: 'The keychain approval request timed out. Approve the keychain prompt and retry.',
  cancelTask: (label: string) => `Cancel ${label}`,
  inRepository: (label: string, repository: string) => `${label} in ${repository}`,
  retryTask: (label: string) => `Retry ${label}`,
  dismissTask: (label: string) => `Dismiss ${label}`,
  progress: (label: string) => `${label} progress`,
  percent: (value: number) => `${value}%`,
  count: (completed: number, total: number | null) => total === null
    ? completed.toLocaleString(UI_LOCALE) : `${completed.toLocaleString(UI_LOCALE)} / ${total.toLocaleString(UI_LOCALE)}`,
  elapsed: formatElapsed,
  waited: (milliseconds: number) => `${QUEUED_LABEL} ${formatElapsed(milliseconds)}`,
  announceRunning: (label: string, others: number) => others === 0 ? label : `${label}, ${others} more`,
  announceQueued: (label: string, others: number) => others === 0 ? `${label} queued` : `${label} queued, ${others} more`,
} as const
