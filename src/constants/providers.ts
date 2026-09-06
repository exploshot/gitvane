export const PROVIDER_COPY = {
  unavailableAccount: 'Saved account unavailable',
  retryAccounts: 'Retry saved accounts',
  title: 'Pull requests', connectTitle: 'Connect an account', connect: 'Connect account',
  github: 'GitHub', gitlab: 'GitLab', cloud: 'Cloud', selfHosted: 'Self-hosted',
  provider: 'Provider', hosting: 'Hosting', apiOrigin: 'API URL', webOrigin: 'Web URL',
  token: 'Access token', tokenKind: 'Token type', personal: 'Personal access token', oauth: 'OAuth access token',
  tokenHelp: 'Use a token with repository read access and permission to submit reviews. Tokens are saved in the OS keychain.',
  transport: 'Connection options', proxy: 'Proxy URL', ca: 'Trusted CA certificate (PEM)',
  account: 'Account', addAccount: 'Add account', disconnect: 'Disconnect',
  repository: 'Repository', repositoryPath: 'Repository path', repositoryExample: 'owner/repository or group/subgroup/project',
  map: 'Open repository', chooseRepository: 'Choose a repository', moreRepositories: 'More repositories',
  noAccounts: 'Connect a GitHub or GitLab account to load pull requests and merge requests.',
  noRepository: 'Choose a repository or enter its path.', noRequests: 'No open pull requests or merge requests.',
  refresh: 'Refresh', back: 'Back to requests', loading: 'Loading…', more: 'Load more',
  files: 'Files changed', comments: 'Review comments', checks: 'Checks',
  noFiles: 'No changed files.', noComments: 'No review comments.', noChecks: 'No checks reported for this head.',
  selectFile: 'Select a file to view its diff.', patchUnavailable: 'The provider did not include a patch for this file.',
  draft: 'Draft', fork: 'From a fork', resolved: 'Resolved', outdated: 'Outdated',
  review: 'Submit a review', reviewBody: 'Review comment', comment: 'Comment', approve: 'Approve', requestChanges: 'Request changes',
  submit: 'Submit review', submitting: 'Submitting…', confirmed: 'Review submitted',
  uncertain: 'Submission not confirmed. Check the provider before retrying.',
  gitlabApproval: 'GitLab approvals do not include a comment. Submit your comment separately before approving.',
  openProvider: 'Open in provider', closeConnect: 'Close connection form',
  connectFailed: 'Could not connect the account.', operationFailed: 'Provider operation failed.',
  pageLimit: 'The page limit was reached. Narrow the selection or open the provider.',
  noSelection: 'Select a request to review.', missingConnection: 'Select a connected account.',
  missingRepository: 'Select a repository.', missingReview: 'Select a review.',
  emptyReview: 'Enter a review comment.', head: 'Head', partial: 'Some provider data could not be loaded:',
  closed: 'closed', merged: 'merged', locked: 'locked', open: 'open',
} as const

export const PROVIDER_ENDPOINTS = {
  gitHub: { api: 'https://api.github.com', web: 'https://github.com' },
  gitLab: { api: 'https://gitlab.com/api/v4', web: 'https://gitlab.com' },
} as const

export const PROVIDER_PAGE_LIMIT = 20
