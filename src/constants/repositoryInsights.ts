export const INSIGHTS_DAY_MS = 86_400_000
export const INSIGHTS_HISTORY_DAYS = 36_600
export const INSIGHTS_DEFAULT_DAYS = 365
export const INSIGHTS_SELECTION_LIMIT = 200
export const INSIGHTS_LARGEST_INITIAL_LIMIT = 10
export const INSIGHTS_POLL_MS = 1_000
export const INSIGHTS_HOURS = 24
export const INSIGHTS_SECONDS_PER_MINUTE = 60
export const INSIGHTS_MINUTES_PER_HOUR = 60
export const INSIGHTS_EPOCH_WEEKDAY_OFFSET = 3
export const INSIGHTS_PERCENT = 100
export const INSIGHTS_DATE_CHARS = 10
export const INSIGHTS_CALENDAR_DAYS = 366
export const INSIGHTS_CHART_HEIGHT = 240
export const INSIGHTS_CHART_TOP = 8
export const INSIGHTS_CHART_BOTTOM = 204
export const INSIGHTS_AXIS_TICKS = 4
export const INSIGHTS_NICE_STEPS = [1, 2, 2.5, 5, 10] as const
export const INSIGHTS_DATE_TICKS = 5
export const INSIGHTS_CALENDAR_LABEL_WIDTH = 28
export const INSIGHTS_CALENDAR_GAP = 2
export const INSIGHTS_CALENDAR_MIN_CELL = 10
export const INSIGHTS_CALENDAR_MAX_CELL = 20
export const INSIGHTS_CALENDAR_SIDE_BY_SIDE_MAX_WEEKS = 26
export const INSIGHTS_PUNCH_LABEL_WIDTH = 28
export const INSIGHTS_DIAMETER_FACTOR = 2
export const INSIGHTS_CHART_BAR_GAP = 1
export const INSIGHTS_CHART_BAR_GAP_DIVISOR = 4
export const INSIGHTS_CHART_BAR_MAX_WIDTH = 32
export const INSIGHTS_CHART_MIN_WIDTH = 1
export const INSIGHTS_TICK_PRECISION = 100_000_000
export const INSIGHTS_TOOLTIP_EDGE_PERCENT = 15
export const INSIGHTS_TOOLTIP_MAX_WIDTH = 240
export const INSIGHTS_PUNCH_MIN_RADIUS = 3
export const INSIGHTS_PUNCH_MAX_RADIUS = 10
export const INSIGHTS_PUNCH_HOUR_LABEL_STEP = 4
export const INSIGHTS_DATE_PRESETS = [30, 90, 365, 0] as const
export const INSIGHTS_GROUPINGS = ['day', 'week', 'month'] as const
export const INSIGHTS_WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as const
export const INSIGHTS_HEAT_CLASSES = ['insights-heat-0', 'insights-heat-1', 'insights-heat-2', 'insights-heat-3', 'insights-heat-4'] as const

export const INSIGHTS_COPY = {
  heading: 'Repository insights',
  tab: 'Insights',
  calendar: 'Contribution calendar',
  calendarWindow: 'Showing the latest year of contributions',
  less: 'Less',
  moreActivity: 'More',
  activity: 'Activity',
  dateRange: 'Date range',
  all: 'All',
  days: (count: number) => count === INSIGHTS_DEFAULT_DAYS ? '1y' : `${count}d`,
  customRange: 'Custom range',
  activeDays: 'Active days',
  totalCommits: 'Total commits',
  totalAdditions: 'Total additions',
  totalDeletions: 'Total deletions',
  noActivity: 'No activity in this date range',
  loadingState: 'Preparing repository activity…',
  refreshing: 'Updating the selected range…',
  buildingCounts: 'Building repository activity…',
  buildingLines: 'Building line statistics…',
  volumeSummary: (count: string) => `${count} commits in this range`,
  churnSummary: (added: string, deleted: string) => `${added} added · ${deleted} deleted`,
  punchCard: 'Commit times (UTC)',
  punchLegend: (count: string) => `${count} commits`,
  volume: 'Commit volume',
  churn: 'Lines added and deleted',
  largest: 'Largest commits',
  showMore: 'Show more',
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
  dayCell: (day: string, count: string) => `${day}: ${count} commits`,
  punchCell: (weekday: string, hour: number, count: string) => `${weekday} ${hour}:00 UTC: ${count} commits`,
  volumeCell: (day: string, count: string, additions: string, deletions: string) =>
    `${day}: ${count} commits, ${additions} added, ${deletions} deleted`,
  churnCell: (day: string, count: number, kind: string) => `${day}: ${count} ${kind}`,
} as const
