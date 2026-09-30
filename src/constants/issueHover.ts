export const ISSUE_HOVER = { delayMs: 300, closeDelayMs: 120, width: 380, margin: 12, gap: 8, layer: 100, maxPrefixes: 16, maxPrefixBytes: 16, maxIssueNumberDigits: 10 } as const
export const ISSUE_HOVER_COPY = {
  label: 'Issue details', loading: 'Loading issue…', notFound: 'This issue was not found or you do not have access.',
  signInRequired: 'Sign in to this issue tracker to view details.', unavailable: 'Issue details are unavailable. Try again later.',
  open: 'Open issue', close: 'Close issue details', type: 'Type', state: 'Status', priority: 'Priority', assignees: 'Assignees',
  unassigned: 'Unassigned', due: 'Due', resolved: 'Resolved', invalidDate: 'Date unavailable', invalidConfig: 'Invalid issue prefix configuration',
  chooseSource: 'Choose an issue source',
} as const
