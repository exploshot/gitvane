export const PERFORMANCE_LIMITS = {
  graphPageSize: { min: 100, max: 5000, defaultValue: 5000, step: 100 },
  graphNodeLimit: { min: 10000, max: 200000, defaultValue: 200000, step: 1000 },
  refreshIntervalMs: { min: 5000, max: 120000, defaultValue: 15000, step: 1000 },
  reconciliationIntervalMs: { min: 15000, max: 300000, defaultValue: 60000, step: 1000 },
} as const

export const DEFAULT_PERFORMANCE_SETTINGS = {
  graphPageSize: PERFORMANCE_LIMITS.graphPageSize.defaultValue,
  graphNodeLimit: PERFORMANCE_LIMITS.graphNodeLimit.defaultValue,
  refreshIntervalMs: PERFORMANCE_LIMITS.refreshIntervalMs.defaultValue,
  reconciliationIntervalMs: PERFORMANCE_LIMITS.reconciliationIntervalMs.defaultValue,
} as const

export const PERFORMANCE_FIELDS = [
  { key: 'graphPageSize', label: 'History page size', hint: 'Commits requested per page.', unit: 'count', ...PERFORMANCE_LIMITS.graphPageSize },
  { key: 'graphNodeLimit', label: 'History load limit', hint: 'Maximum commits in the history view.', unit: 'count', ...PERFORMANCE_LIMITS.graphNodeLimit },
  { key: 'refreshIntervalMs', label: 'Repository polling interval', hint: 'When file watching is unavailable.', unit: 'milliseconds', ...PERFORMANCE_LIMITS.refreshIntervalMs },
  { key: 'reconciliationIntervalMs', label: 'Repository reconciliation interval', hint: 'While file watching is active.', unit: 'milliseconds', ...PERFORMANCE_LIMITS.reconciliationIntervalMs },
] as const

export type PerformanceKey = (typeof PERFORMANCE_FIELDS)[number]['key']

export const PERFORMANCE_COPY = {
  group: 'Performance',
  invalid: 'The performance value is outside its allowed range.',
} as const
