import { pluralize, pluralNoun } from '@/utils/pluralize'

export const WORKSPACE_COPY = {
  title: 'Workspace',
  recent: 'Recent repositories',
  resume: 'Resume',
  open: 'Open repository',
  openRecent: 'Open',
  active: 'Current',
  filter: 'Filter repositories by name or path',
  noMatches: 'No repositories match your search.',
  attention: 'Needs your attention',
  idle: 'Open a repository to see local changes and conflicts.',
  loading: 'Loading repository status…',
  unavailable: 'Repository status is unavailable.',
  unavailableBadge: 'Unavailable',
  attentionBadge: 'Needs attention',
  remoteSessionExpiredName: 'Remote repository',
  remoteSessionExpiredPath: 'Remote session ended',
  reopenRecent: 'Reopen',
  missingPath: 'This folder no longer exists. Remove it from recents or choose it again.',
  clear: 'Working tree is clean.',
  retry: 'Retry repository',
  changes: (count: number) => `${pluralize(count, 'file')} ${pluralNoun(count, 'has', 'have')} uncommitted changes`,
  conflicts: (count: number) => `${pluralize(count, 'file')} ${pluralNoun(count, 'needs', 'need')} conflict resolution`,
  reviewChanges: 'Review changes',
  resolve: 'Resolve conflicts',
  detached: 'This repository is not on a branch',
  inspectBranch: 'View branches',
  refresh: 'Refresh',
  refreshing: 'Refreshing…',
  focusRefreshUnavailable: 'Automatic refresh on app focus is unavailable. Use Refresh to update repository status.',
  checking: 'Checking status…',
  notChecked: 'Status not checked',
  openToCheck: 'Access not granted. Reopen this repository to continue.',
  identityChangedSource: 'Repository access',
  remoteReopenFailed: 'Could not reopen this remote repository.',
  accessUnavailable: 'Repository access is unavailable',
  stale: 'Showing the last saved status.',
  branchUnavailable: 'Branch comparison unavailable',
  noUpstream: 'No upstream',
  synchronized: 'Up to date with upstream',
  detachedHead: 'Detached HEAD',
  unbornHead: 'No commits yet',
  cleanSummary: 'Clean',
  previousClean: 'Previously clean',
  changedFiles: (count: number) => `${count} changed ${pluralNoun(count, 'file')}`,
  conflictFiles: (count: number) => pluralize(count, 'conflict'),
  ahead: (count: number) => `${count} ahead`,
  behind: (count: number) => `${count} behind`,
  checked: (time: string) => `Checked ${time}`,
  knownClear: 'No changes or conflicts in the available status.',
  noStatus: 'No repository status is available yet.',
  snapshot: 'Showing the last saved status',
  invalidSummary: 'Repository status could not be read.',
  invalidGrantResponse: 'Repository access response is invalid.',
  invalidStatusResponse: 'Working-tree status response is invalid.',
  invalidBranchesResponse: 'Branch comparison response is invalid.',
  removeRecent: 'Remove from recents',
  recentRemoved: 'Repository removed from recents.',
  recentRemoveFailed: 'Could not remove this repository from recents. Check storage access and try again.',
  recentRestoreFailed: 'Could not restore this repository to recents. Check storage access and try again.',
  recentEntryInvalid: 'This repository could not be saved to recents because its entry is invalid.',
} as const

export const DASHBOARD_SUMMARY_CONCURRENCY = 2
export const DASHBOARD_CARD_ROW_LIMIT = 3
export const DASHBOARD_CHECKED_TIME_FORMAT = { hour: 'numeric', minute: '2-digit' } as const

export const DASHBOARD_ATTENTION_COPY = {
  conflicts: 'Conflicts',
  changes: 'Uncommitted changes',
  branches: 'Branch state',
  clear: 'No local changes or conflicts need attention.',
  partialClear: 'No changes or conflicts in the repositories we checked.',
  empty: 'Open a repository to see changes and conflicts here.',
  unavailable: 'Open a repository from the list to check its status.',
  checking: 'Checking repositories…',
  staleAction: 'Open to check again',
  incomplete: (count: number) => `${pluralize(count, 'repository', 'repositories')} could not be checked.`,
  showIncomplete: 'Open repository status',
  statusFilter: 'Repository status',
  clearStatusFilter: 'Show all repositories',
  showAll: (count: number) => `Show all (${count})`,
  statusFilterClear: 'No repositories to show.',
  pending: 'Opening…',
  openFailed: 'The repository could not be opened. Try opening it from the repository list.',
  refreshFailed: 'Could not check this repository. Try Refresh in the repository list.',
  actionLabel: (action: string, repository: string) => `${action} in ${repository}`,
} as const

export const DASHBOARD_ROW_COPY = {
  repository: 'Repository',
  branch: 'Branch',
  changes: 'Changes',
  sync: 'Sync',
  action: 'Open / last checked',
  moreActions: 'Repository actions',
  undo: 'Undo',
  unknown: '—',
  synchronized: 'Up to date',
  previouslySynchronized: 'Previously up to date',
  openTab: 'From open tab',
  lastOpened: (date: string) => `Last opened ${date}`,
} as const

export const DASHBOARD_CONNECTION_COPY = {
  title: 'Pull requests & reviews',
  openReviews: 'View pull requests',
  accountsConnected: (count: number) => `${pluralize(count, 'account')} connected`,
  connected: (accounts: string) => `Connected as ${accounts}.`,
  notConnected: 'Not connected',
  unavailable: (count: number) => `${count} saved ${pluralNoun(count, 'account is', 'accounts are')} unavailable.`,
  connectAccount: 'Connect a GitHub or GitLab account in Settings → Git host accounts.',
  accountSeparator: ', ',
} as const

export interface DashboardProviderState {
  accounts: readonly { login: string }[]
  unavailable: readonly unknown[]
}

export interface DashboardConnectionState {
  badge: string
  detail: string
  actionable: boolean
}

export function dashboardReviewsState(state: DashboardProviderState): DashboardConnectionState {
  const accounts = state.accounts.map((account) => account.login).join(DASHBOARD_CONNECTION_COPY.accountSeparator)
  const unavailable = DASHBOARD_CONNECTION_COPY.unavailable(state.unavailable.length)
  if (state.accounts.length > 0) {
    return {
      badge: DASHBOARD_CONNECTION_COPY.accountsConnected(state.accounts.length),
      detail: state.unavailable.length > 0 ? `${DASHBOARD_CONNECTION_COPY.connected(accounts)} ${unavailable}` : DASHBOARD_CONNECTION_COPY.connected(accounts),
      actionable: true,
    }
  }
  return {
    badge: DASHBOARD_CONNECTION_COPY.notConnected,
    detail: state.unavailable.length > 0 ? `${unavailable} ${DASHBOARD_CONNECTION_COPY.connectAccount}` : DASHBOARD_CONNECTION_COPY.connectAccount,
    actionable: false,
  }
}
