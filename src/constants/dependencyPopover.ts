import type { IconName } from '@/constants/shell'
import type { DEPENDENCY_STATUS_COPY } from '@/constants/dependencyInsights'

export const DEPENDENCY_POPOVER = {
  delayMs: 300, closeDelayMs: 120, width: 380, margin: 12, gap: 8, layer: 100,
  maxFindings: 256, maxLinks: 32, maxLinkLength: 4096,
} as const
export const DEPENDENCY_POPOVER_COPY = {
  label: 'Dependency details', close: 'Close dependency details', pinned: 'Pinned',
  details: 'View advisory details', security: 'Security', updates: 'Updates',
  declared: 'Declared constraint', resolved: 'Resolved version', unknown: 'Unknown',
  within: 'Latest within constraint', overall: 'Latest stable overall', major: 'Major upgrade available',
  known: 'Release metadata available', offline: 'Release metadata unavailable offline',
  unsupported: 'Release metadata unsupported', releaseUnknown: 'Release availability unknown',
  source: 'Advisory source', osv: 'OSV bulk export', checked: 'Advisory data fetched',
  severity: 'Severity', fixed: 'Fixed versions', licence: 'Source licence',
  link: 'Open advisory', invalidDate: 'Timestamp unavailable',
} as const
export const DEPENDENCY_POPOVER_ICONS: Record<keyof typeof DEPENDENCY_STATUS_COPY, IconName> = {
  clear: 'check', vulnerable: 'warning', unknown: 'circleDot', unsupported: 'fileSymlink',
  stale: 'clock', offline: 'remote', failed: 'failed', invalid: 'x', absent: 'fileMinus', loading: 'spinner',
}
