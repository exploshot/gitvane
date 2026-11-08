export const WORKSPACE_COPY = {
  recent: 'Recent repositories',
  attention: 'Needs your attention',
  unavailable: 'Repository status is unavailable.',
  remoteSessionExpiredName: 'Remote repository',
  missingPath: 'This folder no longer exists. Remove it from recents or choose it again.',
  focusRefreshUnavailable: 'Automatic refresh on app focus is unavailable. Use Refresh to update repository status.',
  checking: 'Checking status…',
  notChecked: 'Status not checked',
  openToCheck: 'Access not granted. Reopen this repository to continue.',
  identityChangedSource: 'Repository access',
  remoteReopenFailed: 'Could not reopen this remote repository.',
  accessUnavailable: 'Repository access is unavailable',
  stale: 'Showing the last saved status.',
  branchUnavailable: 'Branch comparison unavailable',
  snapshot: 'Showing the last saved status',
  invalidGrantResponse: 'Repository access response is invalid.',
  invalidStatusResponse: 'Working-tree status response is invalid.',
  invalidBranchesResponse: 'Branch comparison response is invalid.',
  recentEntryInvalid: 'This repository could not be saved to recents because its entry is invalid.',
} as const

export const DASHBOARD_SUMMARY_CONCURRENCY = 2

export const DASHBOARD_ATTENTION_COPY = {
  checking: 'Checking repositories…',
} as const
