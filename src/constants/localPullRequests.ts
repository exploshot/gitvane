import type {
  LocalCheckStatus,
  LocalCheckVerdict,
  IpcError,
  LocalMergeRefusal,
  LocalPullRequestCreateRefusal,
  LocalPullRequestAdvanceRefusal,
  LocalPullRequestDiffRefusal,
  LocalPullRequestReadRefusal,
  LocalPullRequestState,
  LocalReviewThreadRefusal,
} from '@/types/generated/bindings'
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs'

export const LOCAL_PULL_REQUEST_SESSION_PREFIX = 'localReview:'
export const LOCAL_PULL_REQUEST_OPEN_JOB_PREFIX = 'local-pull-request-open:'
export const LOCAL_PULL_REQUEST_ID_PREFIX = 'local-'
export const LOCAL_PULL_REQUEST_ID_MAX_LENGTH = 64
export const LOCAL_PULL_REQUEST_ID_PATTERN = /^[a-z0-9][a-z0-9_-]*$/
export const LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH = 1024
export const LOCAL_PULL_REQUEST_MIN_BRANCHES = 2
export const LOCAL_REVIEW_REPLY_ID_PREFIX = 'reply-'
export const LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY = 'local-pull-requests-load'

export const LOCAL_PULL_REQUEST_COPY = {
  title: 'Local pull request',
  localBadge: 'Local',
  create: 'Create local pull request',
  createTitle: 'Create a local pull request',
  titleLabel: 'Title',
  baseLabel: 'Base branch',
  headLabel: 'Head branch',
  cancel: 'Cancel',
  empty: 'No local pull requests yet.',
  refreshToLoad: 'Refresh to load local pull requests.',
  noRepository: 'Open a repository to view local pull requests.',
  noBranches: 'Load at least two local branches before creating a local pull request.',
  sameBranch: 'Choose different base and head branches.',
  operationFailed: 'The local pull request operation failed.',
  loadFailed: (reason: string) => `Could not load local pull requests: ${reason}`,
  invalidRepository: 'Could not read local pull requests for this repository. Reopen it and try again.',
  refreshFailed: 'Could not refresh this pull request.',
  retryReview: 'Retry review',
  missing: 'The local pull request no longer exists.',
  files: 'Files',
  comments: 'Comments',
  checks: 'Checks',
  noComments: 'No review threads yet.',
  reviseWithAgent: 'Revise with agent',
  revisionStarted: 'Agent revision started.',
  revisionUnavailable: 'This review is unavailable for an agent revision.',
  revisionFailed: 'The agent revision could not start.',
  humanComment: 'You',
  agentComment: 'Agent',
  reply: 'Reply',
  replyPlaceholder: 'Write a reply',
  resolve: 'Resolve',
  reopen: 'Reopen',
  runChecks: 'Run checks',
  checksUnknown: 'Check status unknown.',
  checksNotRun: 'Checks have not run for this revision.',
  checksGreen: 'Checks passed.',
  checksRed: 'Checks failed.',
  checkPassed: 'Passed',
  checkFailed: 'Failed',
  checkTimedOut: 'Timed out',
  checkLaunchFailed: 'Could not start',
  checkPassedTeardownFailed: 'Passed; cleanup failed',
  checkFailedTeardownFailed: 'Failed; cleanup failed',
  checkUnavailable: 'Unavailable',
  checkFailure: (name: string, status: string) => `${name}: ${status}`,
  checkExitCode: 'Exit code',
  checkVmUnavailable: 'Local checks are unavailable because the VM is not configured.',
  checkGuestTaskUnsupported: 'Local checks are unavailable until guest commands are supported.',
  merge: 'Merge',
  squash: 'Squash',
  targetBranch: 'Target branch',
  targetBranchPlaceholder: 'main',
  mergeSucceeded: 'Local pull request merged.',
  refresh: 'Refresh',
  advance: 'Advance head', advanceHeadLabel: 'New head branch',
  advanceSucceeded: 'Local pull request head advanced.',
  advanceFailed: 'Could not advance the local pull request head.',
  back: 'Back to pull requests',
  state: {
    open: 'Open',
    closed: 'Closed',
  } satisfies Record<LocalPullRequestState, string>,
} as const

export function localPullRequestLoadError(error: IpcError): string {
  return error.code === 'validation'
    ? LOCAL_PULL_REQUEST_COPY.invalidRepository
    : LOCAL_PULL_REQUEST_COPY.loadFailed(error.message)
}

export function localPullRequestReadRefusal(reason: LocalPullRequestReadRefusal): string {
  if (reason.kind === 'NamespaceLimit') {
    return `Too many local pull requests were found (${reason.data.observedAtLeast}; maximum ${reason.data.max}).`
  }
  return `Local pull request metadata is corrupt: ${reason.data.cause}`
}

export function localPullRequestCreateRefusal(reason: LocalPullRequestCreateRefusal): string {
  if (reason.kind === 'Busy') return 'The local pull request changed while it was being created.'
  return reason.data.observedRevisionOid === null
    ? 'A local pull request with this identity already exists.'
    : `A local pull request with this identity already exists at ${reason.data.observedRevisionOid}.`
}

export function localPullRequestAdvanceRefusal(reason: LocalPullRequestAdvanceRefusal): string {
  if (reason.kind === 'Missing') return LOCAL_PULL_REQUEST_COPY.missing
  if (reason.kind === 'Busy') return LOCAL_PULL_REQUEST_COPY.advanceFailed
  if (reason.kind === 'Corrupt') return reason.data.cause
  return `The local pull request changed to ${reason.data.observedRevisionOid ?? reason.data.expectedRevisionOid}. Refresh and try again.`
}

export function localPullRequestDiffRefusal(reason: LocalPullRequestDiffRefusal): string {
  if (reason.kind === 'Missing') return LOCAL_PULL_REQUEST_COPY.missing
  if (reason.kind === 'Corrupt') return `Local pull request metadata is corrupt: ${reason.data.cause}`
  return reason.data.observedRevisionOid === null
    ? 'The local pull request changed before its diff could be read.'
    : `The local pull request changed to ${reason.data.observedRevisionOid}. Refresh to continue.`
}

export function localPullRequestSessionSurface(id: string): string {
  return `${LOCAL_PULL_REQUEST_SESSION_PREFIX}${id}`
}

export function localPullRequestIdFromSurface(surface: string): string | null {
  if (!surface.startsWith(LOCAL_PULL_REQUEST_SESSION_PREFIX)) return null
  const id = surface.slice(LOCAL_PULL_REQUEST_SESSION_PREFIX.length)
  if (id.length === 0 || id.length > LOCAL_PULL_REQUEST_ID_MAX_LENGTH
    || !LOCAL_PULL_REQUEST_ID_PATTERN.test(id)) return null
  return id
}

export function localReviewThreadRefusal(reason: LocalReviewThreadRefusal): string {
  return JSON.stringify(reason)
}

export function localMergeRefusal(reason: LocalMergeRefusal): string {
  return JSON.stringify(reason)
}

export function localCheckVerdictCopy(verdict: LocalCheckVerdict | null): string {
  if (verdict === null) return LOCAL_PULL_REQUEST_COPY.checksUnknown
  if (verdict.kind === 'NotRun') return LOCAL_PULL_REQUEST_COPY.checksNotRun
  if (verdict.kind === 'Green') return LOCAL_PULL_REQUEST_COPY.checksGreen
  return LOCAL_PULL_REQUEST_COPY.checksRed
}

export function localCheckStatusCopy(status: LocalCheckStatus): string {
  if (status.kind === 'Passed') return LOCAL_PULL_REQUEST_COPY.checkPassed
  if (status.kind === 'Failed') return LOCAL_PULL_REQUEST_COPY.checkFailed
  if (status.kind === 'TimedOut') return LOCAL_PULL_REQUEST_COPY.checkTimedOut
  if (status.kind === 'TeardownFailed') {
    return status.data.exitCode === 0
      ? LOCAL_PULL_REQUEST_COPY.checkPassedTeardownFailed
      : LOCAL_PULL_REQUEST_COPY.checkFailedTeardownFailed
  }
  if (status.kind === 'Unavailable') return LOCAL_PULL_REQUEST_COPY.checkUnavailable
  return LOCAL_PULL_REQUEST_COPY.checkLaunchFailed
}

export function localCheckReason(status: LocalCheckStatus): string | null {
  if (status.kind === 'Unavailable' || status.kind === 'LaunchFailed') return status.data.reason
  if (status.kind === 'Failed' || status.kind === 'TeardownFailed') {
    return `${LOCAL_PULL_REQUEST_COPY.checkExitCode}: ${status.data.exitCode}`
  }
  return null
}

export function localMergeTargetBranch(value: string): string {
  return value.startsWith(LOCAL_BRANCH_REF_PREFIX)
    ? value
    : `${LOCAL_BRANCH_REF_PREFIX}${value}`
}
