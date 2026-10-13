import { PR_ROW_HEIGHT_PX } from '@/constants/pullRequestDashboard'

export const ISSUE_MENTION_LOOKUP_LIMIT = 100
export const TRACKER_HOVER_LOOKUP_CONCURRENCY = 3
export const ISSUE_ROW_HEIGHT_PX = PR_ROW_HEIGHT_PX
export const ISSUE_SYNC_INTERVAL_MS = 300_000
export const ISSUE_SYNC_FAILURE_BACKOFF_MS = 600_000
export const ISSUE_SYNC_MINIMUM_DELAY_MS = 1_000
export const ISSUE_TIME_UNIT_MS = 1_000
export const ISSUE_SOURCE_WIDTH_PX = 88
export const ISSUE_TRACKER_FIRST_OFFSET = 0
export const ISSUE_AVATAR_INITIALS_LENGTH = 2
export const ISSUE_STATE_IDS = { open: 'open', inProgress: 'inProgress', closed: 'closed' } as const
export const ISSUE_STATE_OPTIONS = [
  { id: ISSUE_STATE_IDS.open, label: 'Open' },
  { id: ISSUE_STATE_IDS.inProgress, label: 'In progress' },
  { id: ISSUE_STATE_IDS.closed, label: 'Closed' },
] as const
export const ISSUE_SORT_IDS = { updated: 'updated', title: 'title', id: 'id' } as const
export const ISSUE_SORT_OPTIONS = [
  { id: ISSUE_SORT_IDS.updated, label: 'Recently updated' },
  { id: ISSUE_SORT_IDS.title, label: 'Title A–Z' },
  { id: ISSUE_SORT_IDS.id, label: 'Issue ID' },
] as const
export const REPOSITORY_ISSUES_COPY = {
  navigation: 'Issues', title: 'Repository issues', loading: 'Loading repository issues…',
  linkLoading: 'Finding issue provider…',
  empty: 'No open issues in this repository.', continue: 'More provider results may contain issues. Continue to the next page.',
  refresh: 'Refresh', next: 'Next', previous: 'Previous',
  loadMore: 'Load more tracker issues',
  trackerLoading: 'Loading issue trackers…',
  open: 'Open in provider', openFailed: 'Could not open the issue in your browser.',
  loadFailed: 'Could not load repository issues.',
  noRepository: 'Open a repository to see its issues.',
  unavailable: 'This repository is unavailable. Reopen it to see its issues.',
  remoteSessionUnavailable: 'Reconnect to the remote session to see this repository’s issues.',
  authorization: 'Access to this repository has not been granted in this session. Reopen it to see its issues.',
  noRemote: 'This checkout has no remote repository.',
  unrecognizedRemotes: 'No recognized GitHub or GitLab remote was found.',
  unconnectedHost: 'Connect the GitHub or GitLab account for this repository to see its issues.',
  unconnectedAccount: 'Connect the account for this repository to see its issues.',
  trackerUnconfigured: 'Connect an issue tracker or configure a project key for this repository to see its issues.',
  unverifiedCandidate: 'The remote repository could not be confirmed. Refresh provider repositories and try again.',
  connect: 'Connect account', ambiguous: 'More than one provider repository matches this checkout.',
  allSources: 'All sources', github: 'GitHub', gitlab: 'GitLab', youtrack: 'YouTrack', jira: 'Jira Cloud', trackerIssues: 'Tracker issues',
  allOpen: 'All assignees', closed: 'Closed', assigned: 'Assigned to me', mentioned: 'Mentioned in branches',
  source: 'Issue source', filter: 'Issue filter', startWork: 'Start work', branchCreated: 'Issue branch created.',
  prepareFlow: 'Prepare agent flow',
  branchFailed: 'Could not create the issue branch.', trackerFailed: 'Could not load tracker issues.',
  invalidIssueId: 'The issue ID cannot be used in a branch name.',
  signInRequired: 'Reconnect the issue tracker in Settings.', permissionDenied: 'The issue tracker denied access to this project.',
  network: 'The issue tracker is unreachable.', rateLimited: 'The issue tracker is limiting requests.',
  invalidResponse: 'The issue tracker returned an invalid issue response.',
  invalidResponseField: (fieldPath: string) => `The issue tracker returned an invalid issue response (field ${fieldPath}).`,
  issueNotFound: 'A referenced issue was not found.',
  mentionLimit: `Only the first ${ISSUE_MENTION_LOOKUP_LIMIT} referenced issues can be loaded at once.`,
  connectionUnavailable: 'The issue tracker connection is unavailable.',
  providerUnavailable: 'The Git provider is unavailable.',
  providerRateLimited: (retryAt: number | null) => retryAt === null
    ? 'The Git provider rate limit was reached. Retry when it resets.'
    : `The Git provider rate limit was reached. Retry at ${new Date(retryAt).toLocaleTimeString()}.`,
  searchLabel: 'Search issues', searchPlaceholder: 'Search issues…',
  stateFilter: 'Filter issues by state', sort: 'Sort issues',
  synced: (age: string) => `Synced ${age}`, partialSync: (age: string) => `Partially synced ${age}`, notSynced: 'Not synced yet',
  details: 'Issue details', description: 'Description', comments: 'Comments', linkedPullRequests: 'Linked PRs',
  customFields: 'Custom fields', unavailableDetails: 'Issue details are unavailable.',
  noCustomFields: 'No custom fields.', unsupportedCustomFields: 'Custom fields unavailable for this source.',
  emptyComments: 'No comments.', unknownAuthor: 'Unknown author', noLinkedIssues: 'No linked issues.',
  unsupportedLinkedIssues: 'Linked issues unavailable for this source.',
  unsupportedLinkedPullRequests: 'Linked pull requests unavailable for this source.',
  branches: 'Linked branches', linkedIssues: 'Linked issues', noDescription: 'No description available.',
  descriptionExcerpt: 'GitVane currently has only a description preview.',
  detailUnavailable: 'Issue details unavailable', detailLoading: 'Loading issue details…', retryDetail: 'Retry',
  noBranches: 'No linked branches.', noComments: 'No comments.', commentsUnavailable: 'Comments unavailable',
  commentsUnsupported: 'This version of GitVane cannot load issue comments.',
  noLinkedPullRequests: 'No matching open review tabs.', noUpdated: '—',
  noPriority: 'No priority', noAssignee: 'Unassigned', noResults: 'No issues match these filters.',
  columnId: 'Issue', columnTitle: 'Title', columnState: 'State', columnPriority: 'Priority',
  columnAssignee: 'Assignee', columnSource: 'Source', columnUpdated: 'Updated', columnActions: 'Actions',
  contextActions: 'Issue actions', dismissDetails: 'Close issue details',
  shortcutHint: '↑/↓ select · Enter details · S start work · O open in provider · Esc close',
} as const

export const ISSUE_SOURCE_IDS = { all: 'all', github: 'github', gitlab: 'gitlab', youtrack: 'youtrack', jira: 'jira' } as const
export const ISSUE_RELATION_SOURCE_IDS = { github: 'gitHub', gitlab: 'gitLab', youtrack: 'youTrack', jira: 'jira' } as const
export const ISSUE_FILTER_IDS = { open: 'open', assigned: 'assigned', mentioned: 'mentioned' } as const
export const ISSUE_WORK_BRANCH_PREFIX = 'issue/'
export const ISSUE_WORK_BRANCH_PATTERN = /^issue\/((?:[A-Z][A-Z0-9_]*-[1-9][0-9]*|[1-9][0-9]*))-[a-z0-9]+(?:-[a-z0-9]+)*$/
export const ISSUE_WORK_START_POINT = 'HEAD'
export const ISSUE_WORK_SLUG_MAX_LENGTH = 48
export const ISSUE_WORK_EMPTY_SLUG = 'work'
export const trackerIssueToastKey = (path: string, connectionId: string): string => `repository-issues:tracker:${path}:${connectionId}`
