export const EXPLORER_COPY = {
  heading: 'Explorer',
  collapse: 'Collapse Explorer',
  expand: 'Expand Explorer',
  pinned: 'Current branch',
  filter: 'Filter branches and tags',
  noMatches: 'No matching references',
  issues: 'Issues',
  issuesUnavailable: 'Issue connection unavailable',
  issuesDetail: 'Connect an issue provider in repository settings.',
  configure: 'Configure',
  settings: 'Repository settings',
  providerUnknown: 'Provider unknown',
  remoteDetailsUnavailable: 'Remote URL and host are not available from the core yet.',
  statusUnknown: 'Status unavailable',
  missing: 'Worktree missing',
  inspectUnloaded: 'View changes',
  clean: 'Clean',
  inspect: (path: string) => `Inspect worktree: ${path}`,
  changed: (count: number) => `${count} ${count === 1 ? 'change' : 'changes'}`,
  remoteHostHeading: 'Remote host',
  daemonVersion: (version: string) => `Daemon ${version}`,
  activeRepositories: (count: number) => `${count} ${count === 1 ? 'repository' : 'repositories'} open`,
  // see NGG-244: no daemon IPC reports CPU/RAM yet - say so, never invent it.
  hostSpecsUnavailable: 'CPU and memory are not available from the daemon yet.',
  switchToRepository: (label: string) => `Switch to ${label}`,
} as const

export const EXPLORER_UNCHANGED_STATUSES = ['unmodified', 'ignored'] as const
export const EXPLORER_SCROLL_START = 0

export const EXPLORER_REF_ROW_HEIGHT_PX = 28
export const EXPLORER_LIST_OVERSCAN_ROWS = 8
export const EXPLORER_LIST_MAX_HEIGHT_PX = 320
