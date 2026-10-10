export const INSIGHTS_DAY_MS = 86_400_000
export const INSIGHTS_HISTORY_DAYS = 36_600
export const INSIGHTS_DEFAULT_DAYS = 365
export const INSIGHTS_SELECTION_LIMIT = 200
export const INSIGHTS_POLL_MS = 1_000
export const INSIGHTS_HOURS = 24
export const INSIGHTS_SECONDS_PER_MINUTE = 60
export const INSIGHTS_MINUTES_PER_HOUR = 60
export const INSIGHTS_EPOCH_WEEKDAY_OFFSET = 3
export const INSIGHTS_MIN_BAR_PERCENT = 4
export const INSIGHTS_PERCENT = 100
export const INSIGHTS_SHORT_SHA_LENGTH = 8
export const INSIGHTS_DATE_CHARS = 10
export const INSIGHTS_GROUPINGS = ['day', 'week', 'month'] as const
export const INSIGHTS_WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as const
export const INSIGHTS_HEAT_CLASSES = ['bg-elev2', 'bg-green/20', 'bg-green/40', 'bg-green/65', 'bg-green'] as const

export const INSIGHTS_COPY = {
  heading: 'Repository insights',
  tab: 'Insights',
  calendar: 'Contribution calendar',
  punchCard: 'Commit times (UTC)',
  timezone: 'UTC',
  volume: 'Commit volume',
  churn: 'Lines added and deleted',
  largest: 'Largest commits',
  matches: 'Matching commits',
  from: 'From',
  through: 'Through',
  day: 'Day',
  week: 'Week',
  month: 'Month',
  commits: 'commits',
  additions: 'added',
  deletions: 'deleted',
  more: 'Load more commits',
  empty: 'No commits in this date range.',
  unavailable: 'Repository insights are unavailable for this repository.',
  remoteSessionUnavailable: 'The remote session is unavailable. Reconnect to load repository insights.',
  failed: 'Could not read repository insights.',
  snapshotMismatch: 'The repository history changed during the read.',
  loading: 'Reading repository insights',
  dayCell: (day: string, count: number) => `${day}: ${count} commits`,
  punchCell: (weekday: string, hour: number, count: number) => `${weekday} ${hour}:00 UTC: ${count} commits`,
  volumeCell: (day: string, count: number, additions: number, deletions: number) =>
    `${day}: ${count} commits, ${additions} added, ${deletions} deleted`,
  churnCell: (day: string, count: number, kind: string) => `${day}: ${count} ${kind}`,
} as const
