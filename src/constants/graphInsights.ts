export const GRAPH_INSIGHTS_COPY = {
  show: 'Show history insights',
  hide: 'Hide history insights',
  unavailable: 'History insights are unavailable for this repository',
  failed: 'History insights could not be loaded',
  invalid: 'The application returned invalid history insights',
  loading: 'Loading history insights…',
  brushing: 'Filtering commit dates',
  none: 'No commits in this date range',
  excluded: 'Outside selected dates',
  overlay: 'Commit heat',
  off: 'Off',
  churn: 'Churn',
  filesChanged: 'Files changed',
  minimap: 'Commit dates',
  from: 'From date',
  to: 'To date',
  clear: 'Clear date filter',
} as const

export const GRAPH_HEAT_RANGE_LIMIT = 256
export const GRAPH_INSIGHT_UNAVAILABLE_ERROR_CODES: ReadonlySet<string> = new Set([
  'repository_not_found', 'repository_path_unavailable', 'worktree_not_a_working_tree', 'remote_peer_closed',
])
export const GRAPH_HEAT_REQUEST_DELAY_MS = 80
export const GRAPH_HEAT_SATURATION = { churn: 500, filesChanged: 50 } as const
export const GRAPH_HEAT_ALPHA_BASE = 0.08
export const GRAPH_HEAT_ALPHA_RANGE = 0.4
export const GRAPH_HEAT_RGB = '239, 100, 68'
export const GRAPH_HEAT_STRIPE_WIDTH_PX = 4
export const GRAPH_MINIMAP_BAR_MIN_PERCENT = 5
export const GRAPH_MINIMAP_BAR_MAX_PERCENT = 100
export const GRAPH_MINIMAP_MAX_BINS = 64
