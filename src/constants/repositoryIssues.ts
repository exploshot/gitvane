export const ISSUE_MENTION_LOOKUP_LIMIT = 100
export const TRACKER_HOVER_LOOKUP_CONCURRENCY = 3
export const REPOSITORY_UNAVAILABLE_ERROR_CODES = new Set([
  'repository_not_found', 'repository_not_in_session', 'repository_path_unavailable',
  'repository_endpoint_unsupported', 'repo', 'transport',
])
export const REMOTE_SESSION_UNAVAILABLE_ERROR_CODES = new Set(['repository_not_in_session'])

export const REPOSITORY_ISSUES_COPY = {
  navigation: 'Issues', title: 'Repository issues', loading: 'Loading repository issues…',
  linkLoading: 'Finding issue provider…', trackerLoading: 'Loading tracker issues…',
  empty: 'No open issues in this repository.', continue: 'More provider results may contain issues. Continue to the next page.',
  refresh: 'Refresh', next: 'Next', previous: 'Previous',
  loadMore: 'Load more YouTrack issues',
  open: 'Open in provider', openFailed: 'Could not open the issue in your browser.',
  loadFailed: 'Could not load repository issues.',
  noRepository: 'Open a repository to see its issues.',
  unavailable: 'This repository is unavailable. Reopen it to see its issues.',
  noRemote: 'This checkout has no remote repository.',
  unrecognizedRemotes: 'No recognized GitHub or GitLab remote was found.',
  unconnectedHost: 'Connect the GitHub or GitLab account for this repository to see its issues.',
  unconnectedAccount: 'Connect the account for this repository to see its issues.',
  unverifiedCandidate: 'The remote repository could not be confirmed. Refresh provider repositories and try again.',
  connect: 'Connect account', ambiguous: 'More than one provider repository matches this checkout.',
  allSources: 'All sources', github: 'GitHub', gitlab: 'GitLab', youtrack: 'YouTrack',
  allOpen: 'Open', closed: 'Closed', assigned: 'Assigned to me', mentioned: 'Mentioned in branches',
  source: 'Issue source', filter: 'Issue filter', startWork: 'Start work', branchCreated: 'Issue branch created.',
  branchFailed: 'Could not create the issue branch.', trackerFailed: 'Could not load YouTrack issues.',
  invalidIssueId: 'The issue ID cannot be used in a branch name.',
  signInRequired: 'Reconnect YouTrack in Settings.', permissionDenied: 'YouTrack denied access to this project.',
  network: 'YouTrack is unreachable.', rateLimited: 'YouTrack is limiting requests.',
  invalidResponse: 'YouTrack returned an invalid issue response.',
  invalidResponseField: (fieldPath: string) => `YouTrack returned an invalid issue response (field ${fieldPath}).`,
  issueNotFound: 'A referenced issue was not found.',
  mentionLimit: `Only the first ${ISSUE_MENTION_LOOKUP_LIMIT} referenced issues can be loaded at once.`,
  connectionUnavailable: 'The YouTrack connection is unavailable.',
  providerUnavailable: 'The Git provider is unavailable.',
} as const

export const ISSUE_SOURCE_IDS = { all: 'all', github: 'github', gitlab: 'gitlab', youtrack: 'youtrack' } as const
export const ISSUE_FILTER_IDS = { open: 'open', assigned: 'assigned', mentioned: 'mentioned' } as const
export const ISSUE_WORK_BRANCH_PREFIX = 'issue/'
export const ISSUE_WORK_BRANCH_PATTERN = /^issue\/((?:[A-Z][A-Z0-9_]*-[1-9][0-9]*|[1-9][0-9]*))-[a-z0-9]+(?:-[a-z0-9]+)*$/
export const ISSUE_WORK_START_POINT = 'HEAD'
export const ISSUE_WORK_SLUG_MAX_LENGTH = 48
export const ISSUE_WORK_EMPTY_SLUG = 'work'
export const trackerIssueToastKey = (path: string, connectionId: string): string => `repository-issues:youtrack:${path}:${connectionId}`
