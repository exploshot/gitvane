import type { DefinitionEntry, DefinitionSection } from '@/constants/definitionList'
import type { SettingsSectionId } from '@/constants/settings'
import { UI_LOCALE } from '@/constants/locale'
import type { IconName } from '@/constants/shell'
import type { AdvisoryBundleProvenance, DependencyInsight, DependencyInsightSettings, Ecosystem, AdvisoryFreshness, DependencyIdentity, DependencyInsightStatus, DiffLine, SourceSpan } from '@/types/generated/bindings'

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
export const DEPENDENCY_REJECTED_ADVISORY_COPY = 'Rejected advisory records: '

export function dependencyFailureReason(insight: DependencyInsight | null): string | null {
  const reason = insight?.failureReason
  if (reason?.kind !== 'rejectedAdvisoryRecords') return null
  return `${DEPENDENCY_REJECTED_ADVISORY_COPY}${reason.identifiers.join(', ')}`
}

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

export const DEPENDENCY_INSIGHTS_SCHEMA_VERSION = 2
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
  findings: 1_024, aliases: 64, links: 32, ecosystems: 2, digest: 64,
  revision: 256, ranges: 256, affectedVersions: 4_096, url: 8_192,
} as const
const DEPENDENCY_ADVISORY_LINK_PREFIX = 'https://'
const DEPENDENCY_LINK_C0_MAX = 0x1f
const DEPENDENCY_LINK_DEL = 0x7f
const DEPENDENCY_LINK_BACKSLASH = 0x5c

function containsDisallowedAdvisoryLinkCharacter(link: string): boolean {
  for (const character of link) {
    const code = character.charCodeAt(0)
    if (code <= DEPENDENCY_LINK_C0_MAX || code === DEPENDENCY_LINK_DEL || code === DEPENDENCY_LINK_BACKSLASH) return true
  }
  return false
}

export function dependencyAdvisoryLinks(links: readonly string[]): string[] {
  return links.flatMap(link => {
    if (link.length > DEPENDENCY_PAYLOAD_LIMITS.url || !link.startsWith(DEPENDENCY_ADVISORY_LINK_PREFIX)
      || link.trim() !== link || containsDisallowedAdvisoryLinkCharacter(link)) return []
    try {
      const parsed = new URL(link)
      return parsed.protocol === 'https:' && parsed.hostname !== '' && parsed.username === '' && parsed.password === ''
        ? [parsed.href] : []
    } catch {
      return []
    }
  })
}
export const DEPENDENCY_GENERATION_INITIAL = 0
export const DEPENDENCY_GENERATION_STEP = 1
export const DEPENDENCY_EXACT_MATCH_COUNT = 1
export const DEPENDENCY_DETAIL_COPY = {
  securityLoading: 'Loading dependency security', comparisonLoading: 'Comparing dependencies', corpusLoading: 'Loading advisory corpus',
  title: 'Dependency details', close: 'Close dependency details', empty: 'Select a dependency to inspect',
  security: 'Security', releases: 'Update availability', declared: 'Declared constraint', resolved: 'Resolved version',
  manifestPath: 'Manifest path', workspace: 'Workspace root', repositoryRoot: 'Repository root',
  sectionManifest: 'Manifest', sectionUpdates: 'Updates', sectionAdvisory: 'Advisory',
  timestampUnavailable: 'Timestamp unavailable',
  packageSource: 'Package source', alias: 'Alias target', refresh: 'Refresh local analysis',
  unknown: 'Unknown', compare: 'Compare revisions', comparison: 'Revision comparison',
  comparisonUnavailable: 'Version selection is unavailable; comparison uses the selected repository revisions.',
  comparisonEvidence: 'Results use the advisory evidence shown for each revision; they are not a security verdict.',
  baseEvidence: 'Base revision advisory evidence', headEvidence: 'Head revision advisory evidence',
  noEvidence: 'No dependency advisory evidence for this side',
  invalidPayload: 'Invalid dependency analysis payload', identityMismatch: 'Dependency selection could not be resolved unambiguously',
  failed: 'Dependency analysis failed', source: 'Advisory source', revision: 'Bundle revision',
  fetched: 'Advisory data fetched', freshness: 'Advisory freshness', licence: 'Source licence',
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
  fresh: 'Fresh', stale: 'Stale', absent: 'Absent', invalid: 'Invalid', partial: 'Partial', osvBulkExport: 'OSV bulk export',
  noFindings: 'No advisory records returned', noComparison: 'Comparison has not been requested',
} as const
export const DEPENDENCY_CORPUS_FAILURE_COPY = {
  download: 'Download failed', install: 'Install failed', worker: 'Installation worker failed',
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
  historyTag: 'History',
  onlineOn: 'Online',
  onlineOff: 'Offline',
  incomplete: 'Partial',
  onlineEnabled: 'Online release lookup is enabled for public registry dependencies only.',
  onlineDisabled: 'Online scan and release lookup are off. Advisory matching stays local.',
  onlineToggle: 'Allow online scan and release lookup',
  openDependencySettings: 'Open dependency insights settings',
  onlineScan: 'Scan public dependencies online',
  repositoryUnavailable: 'Dependency analysis unavailable: an exact review repository or linked local repository is required.',
  spanUnavailable: 'Some dependency locations are unavailable; those lines are not decorated.',
  truncated: 'Dependency analysis is incomplete because the report was truncated.',
  title: 'Dependency insights',
} as const
export const DEPENDENCY_SUMMARY_COPY = {
  dependencies: (count: number) => `${count} ${count === 1 ? 'dependency' : 'dependencies'}`,
  advisories: (count: number) => `${count} ${count === 1 ? 'advisory' : 'advisories'}`,
  noAdvisories: 'no advisories',
  separator: ' · ',
} as const
export const DEPENDENCY_HEADER_CLASSES = {
  row: 'flex min-w-0 flex-wrap items-center gap-gc-8 border-b border-bd bg-elev px-gc-12 py-gc-6 text-gc-11 text-tx2',
  tag: 'shrink-0 rounded-gc-4 bg-elev2 px-gc-6 py-gc-2 text-gc-10 uppercase tracking-gc-column text-tx3 focus-visible:outline focus-visible:outline-2',
  button: 'inline-flex h-gc-24 w-gc-24 shrink-0 items-center justify-center rounded-gc-4 text-tx2 hover:bg-elev2 hover:text-tx focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed',
} as const
export const DEPENDENCY_SOURCE_FILES = ['package.json', 'Cargo.toml', 'pnpm-lock.yaml', 'Cargo.lock'] as const
export const DEPENDENCY_SOURCE_POSITION_BASE = 1
export const DEPENDENCY_DIFF_LINE_LIMIT = 100_000
export const DEPENDENCY_ONLINE_SCAN_ROW_LIMIT = 1024
export const DEPENDENCY_SETTINGS_SECTION: SettingsSectionId = 'general'
export const ADVISORY_CORPUS_STATUS_EVENT = 'advisory-corpus-status-updated'
export const ADVISORY_CORPUS_ERROR_EVENT = 'advisory-corpus-sync-failed'

export type DependencyDefinitionSectionId = 'manifest' | 'updates' | 'advisory'
export const DEPENDENCY_DEFINITION_SECTION_IDS: readonly DependencyDefinitionSectionId[] = ['manifest', 'updates', 'advisory']

export function dependencyFetchedAt(millis: number | null): string {
  if (millis === null || !Number.isSafeInteger(millis)) return DEPENDENCY_DETAIL_COPY.timestampUnavailable
  const date = new Date(millis)
  if (!Number.isFinite(date.getTime())) return DEPENDENCY_DETAIL_COPY.timestampUnavailable
  return new Intl.DateTimeFormat(UI_LOCALE, { dateStyle: 'medium', timeStyle: 'short', timeZone: 'UTC' }).format(date)
}

export function dependencyDefinitionSections(
  identity: DependencyIdentity,
  insight: DependencyInsight | null,
): Record<DependencyDefinitionSectionId, DefinitionSection> {
  const unknown = DEPENDENCY_DETAIL_COPY.unknown
  const releases = insight !== null && insight.releases.state === 'known' ? insight.releases : null
  const manifest: DefinitionEntry[] = [
    { id: 'manifestPath', label: DEPENDENCY_DETAIL_COPY.manifestPath, value: identity.manifestPath, monospace: true },
    { id: 'workspaceRoot', label: DEPENDENCY_DETAIL_COPY.workspace, value: identity.workspaceRoot === '' ? DEPENDENCY_DETAIL_COPY.repositoryRoot : identity.workspaceRoot, monospace: true },
    { id: 'packageSource', label: DEPENDENCY_DETAIL_COPY.packageSource, value: `${identity.ecosystem} / ${identity.source}` },
  ]
  if (identity.aliasOf !== null) manifest.push({ id: 'alias', label: DEPENDENCY_DETAIL_COPY.alias, value: identity.aliasOf })
  return {
    manifest: { id: 'manifest', heading: DEPENDENCY_DETAIL_COPY.sectionManifest, entries: manifest },
    updates: {
      id: 'updates',
      heading: DEPENDENCY_DETAIL_COPY.sectionUpdates,
      entries: [
        { id: 'declared', label: DEPENDENCY_DETAIL_COPY.declared, value: insight?.declared.raw ?? unknown, monospace: true },
        { id: 'resolved', label: DEPENDENCY_DETAIL_COPY.resolved, value: insight?.resolved?.version ?? unknown, monospace: true },
        { id: 'within', label: DEPENDENCY_DETAIL_COPY.within, value: releases?.latestWithinConstraint ?? unknown, monospace: true },
        { id: 'latest', label: DEPENDENCY_DETAIL_COPY.latest, value: releases?.latestStableOverall ?? unknown, monospace: true },
      ],
    },
    advisory: {
      id: 'advisory',
      heading: DEPENDENCY_DETAIL_COPY.sectionAdvisory,
      entries: [
        { id: 'source', label: DEPENDENCY_DETAIL_COPY.source, value: insight === null ? unknown : DEPENDENCY_DETAIL_COPY.osvBulkExport },
        { id: 'revision', label: DEPENDENCY_DETAIL_COPY.revision, value: insight?.provenance.bundleRevisionSha256 ?? unknown, monospace: true },
        { id: 'fetched', label: DEPENDENCY_DETAIL_COPY.fetched, value: insight === null ? unknown : dependencyFetchedAt(insight.provenance.fetchedAtMillis) },
        { id: 'freshness', label: DEPENDENCY_DETAIL_COPY.freshness, value: insight === null ? unknown : DEPENDENCY_DETAIL_COPY[insight.provenance.freshness] },
      ],
    },
  }
}

export type AdvisoryConfigurationState = 'configured' | 'notConfigured' | 'failed'
export interface AdvisoryConfiguration {
  detailStatus: keyof typeof DEPENDENCY_STATUS_COPY
  corpusFreshness: AdvisoryFreshness | null
  onlineScanEnabled: boolean
}

export function advisoryConfigurationState(configuration: AdvisoryConfiguration): AdvisoryConfigurationState {
  if (configuration.corpusFreshness === 'absent') return 'notConfigured'
  if ((configuration.corpusFreshness === 'fresh' || configuration.corpusFreshness === null)
    && (configuration.detailStatus === 'failed' || configuration.detailStatus === 'invalid')) return 'failed'
  if (configuration.corpusFreshness !== 'fresh') return 'notConfigured'
  return 'configured'
}

export const ADVISORY_CONFIGURATION_COPY: Record<AdvisoryConfigurationState, { title: string; body: string }> = {
  configured: {
    title: 'Advisory matching is configured',
    body: 'Local matching uses the fresh synced corpus. Online lookup for public registry dependencies is controlled separately in settings.',
  },
  notConfigured: {
    title: 'Advisory matching is not configured yet',
    body: 'Local advisory matching requires a fresh corpus. Sync the corpus to restore trustworthy results.',
  },
  failed: {
    title: 'Advisory analysis failed',
    body: 'Syncing the corpus or scanning online does not resolve a failure. Retry the local analysis.',
  },
}
export const ADVISORY_CONFIGURATION_ACTIONS_LABEL = 'Resolve advisory configuration'
export const ADVISORY_CONFIGURATION_ICONS: Record<AdvisoryConfigurationState, IconName> = {
  configured: 'check', notConfigured: 'settings', failed: 'failed',
}
export const ADVISORY_CONFIGURATION_CLASSES: Record<AdvisoryConfigurationState, string> = {
  configured: 'border-bd text-tx3', notConfigured: 'border-ac text-tx2', failed: 'border-red text-red',
}
export const DEPENDENCY_ACTION_CLASSES = 'inline-flex items-center gap-gc-6 rounded-gc-6 border border-bd bg-elev px-gc-10 py-gc-6 text-gc-11_5 text-tx2 hover:border-ac hover:text-tx disabled:opacity-dimmed'
export const DEPENDENCY_SECTION_HEADING_CLASSES = 'text-gc-10_5 font-semibold uppercase tracking-gc-section text-tx3'

export function dependencyEvidenceStatus(bundles: readonly AdvisoryBundleProvenance[]): 'unknown' | 'absent' | 'stale' | 'invalid' {
  if (bundles.length === 0) return 'absent'
  if (bundles.some(bundle => bundle.provenance.freshness === 'invalid')) return 'invalid'
  if (bundles.some(bundle => bundle.provenance.freshness === 'absent')) return 'absent'
  if (bundles.some(bundle => bundle.provenance.freshness === 'stale')) return 'stale'
  return 'unknown'
}
