import type { SettingsSectionId } from '@/constants/settings'
import type { AdvisoryBundleProvenance, DependencyInsightSettings, Ecosystem, AdvisoryFreshness, DependencyIdentity, DependencyInsightStatus, DiffLine, SourceSpan } from '@/types/generated/bindings'

export const DEPENDENCY_DECORATION_LIMITS = { spansPerLine: 128, lineCodeUnits: 65_536, packageNameCodeUnits: 512 } as const
export const DEPENDENCY_TOKEN_CLASSES = 'cursor-pointer rounded-sm underline decoration-dotted underline-offset-2 focus-visible:outline focus-visible:outline-2'
export const DEPENDENCY_STATUS_COPY = {
  clear: 'No known vulnerabilities found',
  vulnerable: 'Known vulnerabilities found',
  unknown: 'Vulnerability status unknown',
  unsupported: 'This dependency source cannot be analysed',
  stale: 'Advisory data is out of date',
  offline: 'Advisory data is unavailable offline',
  failed: 'Dependency analysis failed',
  invalid: 'Advisory data is invalid',
  absent: 'Advisory data is unavailable',
  loading: 'Loading dependency analysis',
} as const
export const DEPENDENCY_STATUS_CLASSES: Record<keyof typeof DEPENDENCY_STATUS_COPY, string> = {
  clear: 'text-green', vulnerable: 'text-red', unknown: 'text-tx3', unsupported: 'text-tx3',
  stale: 'text-amber', offline: 'text-tx3', failed: 'text-red', invalid: 'text-red',
  absent: 'text-tx3', loading: 'text-tx3',
}

export interface DecorationSpan {
  span: SourceSpan
  lineByteStart: number
  content: string
  identity: DependencyIdentity
  version: string | null
  status?: DependencyInsightStatus | 'loading'
  freshness?: AdvisoryFreshness
}
export type DependencyDecorations = ReadonlyMap<string, readonly DecorationSpan[]>
export interface DependencyTokenInteraction {
  decoration: DecorationSpan
  anchor: HTMLButtonElement
  event: Event
}
export interface DependencySegment {
  text: string
  decoration: DecorationSpan | null
}

export function dependencyLineKey(line: DiffLine): string {
  return `${line.origin}:${line.oldLineno}:${line.newLineno}`
}

export function dependencyDecorationState(decoration: DecorationSpan): keyof typeof DEPENDENCY_STATUS_COPY {
  if (decoration.status === undefined) return 'unknown'
  if (decoration.status !== 'clear') return decoration.status
  if (decoration.freshness === undefined) return 'unknown'
  if (decoration.freshness !== 'fresh') return decoration.freshness
  return 'clear'
}

export function dependencySegments(line: DiffLine | null, decorations?: DependencyDecorations): DependencySegment[] | null {
  if (line === null || decorations === undefined) return null
  const spans = decorations.get(dependencyLineKey(line))
  if (spans === undefined || spans.length === 0) return null
  if (spans.length > DEPENDENCY_DECORATION_LIMITS.spansPerLine || line.content.length > DEPENDENCY_DECORATION_LIMITS.lineCodeUnits) return null
  const encoder = new TextEncoder()
  const boundaries = new Map<number, number>([[0, 0]])
  let byteOffset = 0
  let textOffset = 0
  for (const character of line.content) {
    byteOffset += encoder.encode(character).length
    textOffset += character.length
    boundaries.set(byteOffset, textOffset)
  }
  const result: DependencySegment[] = []
  let previousEnd = 0
  for (const decoration of spans) {
    const { span, lineByteStart } = decoration
    if (decoration.identity.name.length === 0 || decoration.identity.name.length > DEPENDENCY_DECORATION_LIMITS.packageNameCodeUnits
      || decoration.content !== line.content || !Number.isSafeInteger(lineByteStart) || lineByteStart < 0
      || !Number.isSafeInteger(span.byteStart) || !Number.isSafeInteger(span.byteEnd)
      || span.line !== (line.origin === 'deletion' ? line.oldLineno : line.newLineno)) return null
    const start = boundaries.get(span.byteStart - lineByteStart)
    const end = boundaries.get(span.byteEnd - lineByteStart)
    if (start === undefined || end === undefined || start < previousEnd || end <= start) return null
    if (start > previousEnd) result.push({ text: line.content.slice(previousEnd, start), decoration: null })
    result.push({ text: line.content.slice(start, end), decoration })
    previousEnd = end
  }
  if (previousEnd < line.content.length) result.push({ text: line.content.slice(previousEnd), decoration: null })
  return result
}

export function dependencyTokenInteraction(decoration: DecorationSpan, event: Event): DependencyTokenInteraction | null {
  if (!(event.currentTarget instanceof HTMLButtonElement)) return null
  return { decoration, anchor: event.currentTarget, event }
}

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

export const DEPENDENCY_PAYLOAD_LIMITS = {
  selectionId: 128, generation: 4_294_967_295,
  insights: 20_000, name: 512, version: 256, path: 4_096, summary: 4_096,
  findings: 256, aliases: 64, links: 32, ecosystems: 2, digest: 64,
  revision: 256, ranges: 256, affectedVersions: 4_096, url: 8_192,
} as const
export const DEPENDENCY_GENERATION_INITIAL = 0
export const DEPENDENCY_GENERATION_STEP = 1
export const DEPENDENCY_EXACT_MATCH_COUNT = 1
export const DEPENDENCY_DETAIL_COPY = {
  title: 'Dependency details', close: 'Close dependency details', empty: 'Select a dependency to inspect',
  security: 'Security', releases: 'Update availability', declared: 'Declared constraint', resolved: 'Resolved version',
  manifest: 'Manifest', workspace: 'Workspace root', repositoryRoot: 'Repository root',
  packageSource: 'Package source', alias: 'Alias target', refresh: 'Refresh local analysis',
  unknown: 'Unknown', compare: 'Compare revisions', comparison: 'Revision comparison',
  comparisonUnavailable: 'Version selection is unavailable; comparison uses the selected repository revisions.',
  comparisonEvidence: 'Results use the advisory evidence shown for each revision; they are not a security verdict.',
  baseEvidence: 'Base revision advisory evidence', headEvidence: 'Head revision advisory evidence',
  noEvidence: 'No dependency advisory evidence for this side',
  invalidPayload: 'Invalid dependency analysis payload', identityMismatch: 'Dependency selection could not be resolved unambiguously',
  failed: 'Dependency analysis failed', source: 'Advisory source', revision: 'Bundle revision',
  fetched: 'Fetched at (Unix milliseconds)', freshness: 'Advisory freshness', licence: 'Source licence',
  affectedVersions: 'Exact affected versions', lastAffected: 'Last affected (inclusive)',
  limit: 'Upper limit (exclusive)', rangeKind: 'Range kind',
  semver: 'Semantic version', ecosystem: 'Ecosystem version',
  severity: 'Severity', fixedVersions: 'Fixed versions', ranges: 'Affected ranges', aliases: 'Aliases',
  introduced: 'Introduced', fixed: 'Fixed', unchanged: 'Unchanged', added: 'Added dependencies',
  removed: 'Removed dependencies', incomparable: 'Unable to compare', within: 'Latest within constraint',
  latest: 'Latest stable overall', major: 'Major upgrade available', corpus: 'Advisory corpus',
  records: 'Advisory records', corpusBytes: 'Corpus bytes / budget',
  syncLocal: 'Download OSV advisory bundles for local matching. No package names are sent.',
  corpusStatus: 'Check corpus status', sync: 'Sync advisory corpus', loading: 'Loading',
  fresh: 'Fresh', stale: 'Stale', absent: 'Absent', invalid: 'Invalid', osvBulkExport: 'OSV bulk export',
  noFindings: 'No advisory records returned', noComparison: 'Comparison has not been requested',
} as const
export const DEPENDENCY_RELEASE_COPY = {
  known: 'Release metadata available', unknown: 'Release availability unknown',
  offline: 'Release metadata unavailable offline', unsupported: 'Release metadata unsupported',
} as const
export const DEPENDENCY_DETAIL_ICONS = {
  clear: 'check', vulnerable: 'warning', unknown: 'search', unsupported: 'eyeOff', stale: 'clock',
  offline: 'remote', failed: 'failed', invalid: 'circleDot', absent: 'fileMinus', loading: 'spinner',
} as const

export const DEPENDENCY_INTEGRATION_COPY = {
  history: 'Historical dependencies checked against current advisories',
  onlineEnabled: 'Online release lookup is enabled for public registry dependencies only.',
  onlineDisabled: 'Online scan and release lookup are off. Advisory matching stays local.',
  onlineToggle: 'Allow online scan and release lookup',
  onlineScan: 'Scan public dependencies online',
  repositoryUnavailable: 'Dependency analysis unavailable: an exact review repository or linked local repository is required.',
  spanUnavailable: 'Some dependency locations are unavailable; those lines are not decorated.',
  truncated: 'Dependency analysis is incomplete because the report was truncated.',
  title: 'Dependency insights',
  linkUnavailable: 'Opening advisory links is unavailable in this build.',
} as const
export const DEPENDENCY_SOURCE_FILES = ['package.json', 'Cargo.toml', 'pnpm-lock.yaml', 'Cargo.lock'] as const
export const DEPENDENCY_SOURCE_POSITION_BASE = 1
export const DEPENDENCY_DIFF_LINE_LIMIT = 100_000
export const DEPENDENCY_SETTINGS_SECTION: SettingsSectionId = 'general'

export function dependencyEvidenceStatus(bundles: readonly AdvisoryBundleProvenance[]): 'unknown' | 'absent' | 'stale' | 'invalid' {
  if (bundles.length === 0) return 'absent'
  if (bundles.some(bundle => bundle.provenance.freshness === 'invalid')) return 'invalid'
  if (bundles.some(bundle => bundle.provenance.freshness === 'absent')) return 'absent'
  if (bundles.some(bundle => bundle.provenance.freshness === 'stale')) return 'stale'
  return 'unknown'
}
