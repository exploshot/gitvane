import type { DependencyInsightSettings, Ecosystem } from '@/types/generated/bindings'

export const DEPENDENCY_INSIGHTS_SCHEMA_VERSION = 1
export const DEPENDENCY_INSIGHTS_DEFAULT_OFFLINE_ONLY = true
export const DEPENDENCY_INSIGHTS_DEFAULT_ONLINE_SCAN_ENABLED = false
export const DEPENDENCY_INSIGHTS_DEFAULT_SYNC_CADENCE_HOURS = 24
export const DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES = 1_073_741_824
export const DEPENDENCY_INSIGHTS_DEFAULT_ENABLED_ECOSYSTEMS: readonly Ecosystem[] = ['npm', 'cratesIo']

export function defaultDependencyInsightSettings(): DependencyInsightSettings {
  return {
    offlineOnly: DEPENDENCY_INSIGHTS_DEFAULT_OFFLINE_ONLY,
    enabledEcosystems: [...DEPENDENCY_INSIGHTS_DEFAULT_ENABLED_ECOSYSTEMS],
    onlineScanEnabled: DEPENDENCY_INSIGHTS_DEFAULT_ONLINE_SCAN_ENABLED,
    syncCadenceHours: DEPENDENCY_INSIGHTS_DEFAULT_SYNC_CADENCE_HOURS,
    corpusBudgetBytes: DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES,
  }
}
