import type {
  LocalPullRequestCreateRefusal,
  LocalPullRequestDiffRefusal,
  LocalPullRequestReadRefusal,
  LocalPullRequestState,
} from '@/types/generated/bindings'

export const LOCAL_PULL_REQUEST_SESSION_PREFIX = 'localReview:'
export const LOCAL_PULL_REQUEST_ID_PREFIX = 'local-'
export const LOCAL_PULL_REQUEST_ID_MAX_LENGTH = 64
export const LOCAL_PULL_REQUEST_ID_PATTERN = /^[a-z0-9][a-z0-9_-]*$/
export const LOCAL_PULL_REQUEST_SHORT_OID_LENGTH = 8
export const LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH = 1024

export const LOCAL_PULL_REQUEST_COPY = {
  title: 'Local pull requests',
  description: 'Review changes between local branches without publishing them.',
  create: 'Create local pull request',
  createTitle: 'Create a local pull request',
  titleLabel: 'Title',
  baseLabel: 'Base branch',
  headLabel: 'Head branch',
  cancel: 'Cancel',
  open: 'Open review',
  empty: 'No local pull requests yet.',
  noRepository: 'Open a repository to view local pull requests.',
  noBranches: 'Load at least two local branches before creating a local pull request.',
  sameBranch: 'Choose different base and head branches.',
  loading: 'Loading local pull requests…',
  operationFailed: 'The local pull request operation failed.',
  missing: 'The local pull request no longer exists.',
  files: 'Files',
  comments: 'Comments',
  checks: 'Checks',
  commentsUnavailable: 'Local review threads are not available yet.',
  checksUnavailable: 'Local checks are not available yet.',
  commentsIntegration: 'Local review threads will connect here.',
  checksIntegration: 'Local check results will connect here.',
  refresh: 'Refresh',
  back: 'Back to pull requests',
  state: {
    open: 'Open',
    closed: 'Closed',
  } satisfies Record<LocalPullRequestState, string>,
} as const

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

export function shortLocalOid(oid: string): string {
  return oid.slice(0, LOCAL_PULL_REQUEST_SHORT_OID_LENGTH)
}
