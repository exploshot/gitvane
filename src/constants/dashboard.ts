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

export const DASHBOARD_CONNECTION_COPY = {
  accountsConnected: (count: number) => `${count} ${count === 1 ? 'account' : 'accounts'} connected`,
  connected: (accounts: string) => `Connected as ${accounts}.`,
  notConnected: 'Not connected',
  unavailable: (count: number) => `${count} saved ${count === 1 ? 'account is' : 'accounts are'} unavailable.`,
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

export const DASHBOARD_CONNECTIONS = [
  { id: 'issues', icon: 'tag', title: 'Assigned issues', detail: 'Issue-provider integration is not connected to the desktop app.' },
  { id: 'reviews', icon: 'pullRequests', title: 'Pull requests & reviews' },
  { id: 'agents', icon: 'agents', title: 'Agents', detail: 'The AgentQ prototype is separate. Desktop agent runs and dispatch are not connected yet.' },
] as const satisfies readonly { id: string; icon: IconName; title: string; detail?: string }[]
