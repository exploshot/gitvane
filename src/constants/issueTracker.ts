export const ISSUE_TRACKER_COPY = {
  title: 'YouTrack', add: 'Connect YouTrack', label: 'Connection name', url: 'YouTrack URL', token: 'Permanent token',
  save: 'Connect', update: 'Replace token', disconnect: 'Disconnect', prefixes: 'Issue prefixes',
  prefixHint: 'Uppercase project keys, separated by commas. At most 16 prefixes per repository.',
  bind: 'Save prefixes', unbind: 'Remove prefixes', loading: 'Loading issue tracker settings…',
  unavailable: 'Issue tracker settings could not be loaded. Try again.', failed: 'The issue tracker request failed. Try again.',
  connected: 'YouTrack connected.', disconnected: 'YouTrack disconnected.', bound: 'Issue prefixes saved.', unbound: 'Issue prefixes removed.',
  partial: 'Connection setup is incomplete. Credentials may have changed; settings were not saved.',
  cleanup: 'Remove remaining credentials', retry: 'Retry', required: 'Enter a connection name, HTTPS URL and token.',
  invalidPrefixes: 'Use unique uppercase project keys (up to 16 characters), with at most 16 total prefixes.',
  noRepository: 'Open a repository to configure issue prefixes.', reviewRepository: 'Issue references from',
  noAssociation: 'No repository selected', openFailed: 'The issue could not be opened.', open: 'Preview issue',
} as const
export const ISSUE_TRACKER_LIMITS = { label: 128, url: 2048, prefixes: 16, prefixLength: 16 } as const
export const ISSUE_INTAKE_COPY = {
  title: 'Assigned open issues', navigation: 'Issues', project: 'Project', loading: 'Loading assigned issues…',
  missingMapping: 'Configure a project key for this repository to see assigned issues.',
  empty: 'No assigned open issues in this project.', next: 'Next', previous: 'Previous',
  refresh: 'Refresh', open: 'Open in tracker', start: 'Start work',
  dispatch: 'Dispatch agent', dispatchUnavailable: 'Agent dispatch is unavailable until the MCP agent runtime is built.',
  stale: 'Offline or unavailable. Showing a saved snapshot from',
  signInRequired: 'Sign in to YouTrack to load assigned issues.',
  permissionDenied: 'This account cannot read assigned issues in this project.',
  network: 'YouTrack is offline or unreachable.', rateLimited: 'YouTrack is rate limiting requests.', retrySeconds: 'seconds.',
  invalidResponse: 'YouTrack returned an invalid issue list.',
  connectionUnavailable: 'YouTrack could not load assigned issues.',
  startFailed: 'Could not create the issue branch.', started: 'Issue branch created.',
  openFailed: 'Could not open the issue in the tracker.',
} as const
export const ISSUE_INTAKE_BRANCH = { prefix: 'issue/', startPoint: 'HEAD' } as const
