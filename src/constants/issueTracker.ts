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
