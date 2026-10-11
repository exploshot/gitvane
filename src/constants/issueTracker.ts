export const ISSUE_TRACKER_COPY = {
  title: 'YouTrack', add: 'Connect YouTrack', label: 'Connection name', url: 'YouTrack URL', token: 'Permanent token',
  save: 'Connect', update: 'Replace token', disconnect: 'Disconnect', prefixes: 'Project key override',
  prefixHint: 'Keys are detected from branch names and commit subjects. Enter uppercase keys separated by commas to override detection.',
  bind: 'Save override', unbind: 'Clear override', loading: 'Loading issue tracker settings…',
  unavailable: 'Issue tracker settings could not be loaded. Try again.', failed: 'The issue tracker request failed. Try again.',
  connected: 'YouTrack connected.', disconnected: 'YouTrack disconnected.', bound: 'Project key override saved.', unbound: 'Project key override cleared.',
  partial: 'Connection setup is incomplete. Credentials may have changed; settings were not saved.',
  cleanup: 'Remove remaining credentials', retry: 'Retry', required: 'Enter a connection name, HTTPS URL and token.',
  invalidPrefixes: 'Use unique uppercase project keys (up to 16 characters), with at most 16 total prefixes.',
  noRepository: 'Open a repository to set a project key override.', reviewRepository: 'Issue references from',
  noAssociation: 'No repository selected', openFailed: 'The issue could not be opened.', open: 'Preview issue',
} as const
export const ISSUE_TRACKER_LIMITS = { label: 128, url: 2048 } as const
export const REVIEW_TITLE_ISSUE_SUFFIX_PATTERN = /\s*\[([A-Z][A-Z0-9_]*-[0-9]+)\]$/
