import type { IconName } from '@/constants/shell'

export const WORKSPACE_COPY = {
  title: 'Your workspace',
  recent: 'Recent repositories',
  resume: 'Resume',
  open: 'Open repository',
  active: 'Current workspace',
  filter: 'Filter repositories by name or path',
  noMatches: 'No repositories match your search.',
  attention: 'Needs your attention',
  scope: 'Current repository · last loaded status',
  idle: 'Open a repository to see local changes and conflicts.',
  loading: 'Loading repository status…',
  unavailable: 'Repository status is unavailable.',
  clear: 'No local changes or conflicts in the loaded status.',
  retry: 'Retry repository',
  changes: (count: number) => `${count} ${count === 1 ? 'file has' : 'files have'} uncommitted changes`,
  conflicts: (count: number) => `${count} ${count === 1 ? 'file needs' : 'files need'} conflict resolution`,
  reviewChanges: 'Review changes',
  resolve: 'Resolve conflicts',
  detached: 'This workspace has a detached HEAD',
  inspectBranch: 'Inspect branches',
  connections: 'Workflow integrations',
  notAvailable: 'Not available yet',
  sourceScope: 'Only the current repository has loaded status. Other recent entries show their last-opened date.',
} as const

export const DASHBOARD_CONNECTIONS = [
  { id: 'issues', icon: 'tag', title: 'Assigned issues', detail: 'Issue-provider integration is not connected to the desktop app.' },
  { id: 'reviews', icon: 'pullRequests', title: 'Pull requests & reviews', detail: 'Review requests and checks will appear when forge integration is available.' },
  { id: 'agents', icon: 'agents', title: 'Agents', detail: 'The AgentQ prototype is separate. Desktop agent runs and dispatch are not connected yet.' },
] as const satisfies readonly { id: string; icon: IconName; title: string; detail: string }[]
