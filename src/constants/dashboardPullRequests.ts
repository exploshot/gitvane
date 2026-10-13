import type { PrInboxBucket, PrInboxFilter } from '@/types/generated/bindings'

export const DASHBOARD_PR_LIMIT = 4
export const DASHBOARD_PR_ALL_ID = 'all'
export const DASHBOARD_PR_BUCKETS: readonly PrInboxBucket[] = ['reviewRequested', 'authored']
export const DASHBOARD_PR_FILTER: PrInboxFilter = { query: null, includeDrafts: true }
export const DASHBOARD_PR_EVENT_ERROR_KEY = 'dashboard-pr:events'
export const DASHBOARD_PR_LOAD_ERROR_KEY = 'dashboard-pr:load'
export const DASHBOARD_PR_SYNC_ERROR_KEY = 'dashboard-pr:sync'
export const DASHBOARD_PR_MESSAGE_SUBJECT = 'dashboard'
export const DASHBOARD_PR_COPY = {
  title: 'Pull requests',
  refresh: 'Refresh',
  refreshing: 'Refreshing…',
  loading: 'Loading pull requests…',
  viewAll: 'View all pull requests',
  draft: 'Draft',
  updated: (relative: string) => `Updated ${relative}`,
  account: (identity: string) => `Account: ${identity}`,
  details: 'Technical details',
  unavailable: 'Couldn’t load pull requests. Refresh to try again.',
  refreshFailed: 'Couldn’t refresh pull requests. Showing the last loaded results.',
  incomplete: 'Some results are missing or out of date. Refresh to try again.',
  reconnect: 'Reconnect an account in Settings to load all pull requests.',
  neverSynced: 'Refresh to load pull requests from your connected accounts.',
  truncated: 'Showing recent pull requests. Open the inbox to see more.',
  teamUnavailable: 'Team review requests may be missing.',
  eventsUnavailable: 'Live updates are unavailable. Use Refresh to check for changes.',
  invalidEvent: 'The pull request update could not be read. Refresh to try again.',
  heading: {
    reviewRequested: 'Awaiting your review',
    authored: 'Your open pull requests',
  },
  empty: {
    reviewRequested: 'No pull requests awaiting your review.',
    authored: 'You have no open pull requests.',
  },
} as const
