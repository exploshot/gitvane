import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type {
  AdvisoryBundleProvenance, AdvisoryCorpusStatus, AdvisoryCorpusSyncOutcome, CorpusSyncFailureReason, DependencyAnalysisScope, DependencyComparison, DependencyIdentity,
  DependencyInsight, DependencyInsightReport, DependencyInsightSelector, Ecosystem, EcosystemAdvisoryCount, SyncAdvisoryCorpusRequest,
  WorkspaceReview, ScheduledCorpusSnapshot,
} from '@/types/generated/bindings'
import { DEPENDENCY_DETAIL_COPY, DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DEPENDENCY_ONLINE_SCAN_ROW_LIMIT, DEPENDENCY_PAYLOAD_LIMITS as LIMIT } from '@/constants/dependencyInsights'

const CORPUS_SYNC_FAILURE_REASONS = ['download', 'install', 'worker'] as const satisfies readonly CorpusSyncFailureReason[]

function fields(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}
function text(value: unknown, maximum: number, empty = false): value is string {
  return typeof value === 'string' && (empty || value.length > 0)
    && value.length <= maximum && new TextEncoder().encode(value).length <= maximum
}
function optionalText(value: unknown, maximum: number): boolean {
  return value === null || text(value, maximum)
}
function count(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0
}
function list(value: unknown, maximum: number, guard: (item: unknown) => boolean): value is unknown[] {
  return Array.isArray(value) && value.length <= maximum && value.every(guard)
}
function ecosystem(value: unknown): value is Ecosystem {
  return value === 'npm' || value === 'cratesIo'
}
function relativePath(value: unknown, empty = false): boolean {
  return text(value, LIMIT.path, empty) && (empty && value === '' || !/[\\:]/.test(value) && !/\p{Cc}/u.test(value)
    && value.split('/').every(part => part !== '' && part !== '.' && part !== '..'))
}
function identity(value: unknown): value is DependencyIdentity {
  return fields(value) && ecosystem(value.ecosystem) && text(value.name, LIMIT.name)
    && optionalText(value.aliasOf, LIMIT.name) && relativePath(value.manifestPath)
    && relativePath(value.workspaceRoot, true)
    && ['registry', 'git', 'path', 'privateRegistry', 'unsupported'].includes(String(value.source))
}
function span(value: unknown): boolean {
  return value === null || fields(value) && count(value.byteStart) && count(value.byteEnd)
    && value.byteEnd > value.byteStart && count(value.line) && value.line > 0 && count(value.column)
}
function provenance(value: unknown): boolean {
  return fields(value) && value.source === 'osvBulkExport'
    && (value.bundleRevisionSha256 === null || text(value.bundleRevisionSha256, LIMIT.digest)
      && value.bundleRevisionSha256.length === LIMIT.digest && /^[0-9a-f]+$/.test(value.bundleRevisionSha256))
    && (value.fetchedAtMillis === null || count(value.fetchedAtMillis))
    && ['fresh', 'stale', 'absent', 'invalid'].includes(String(value.freshness))
    && (value.freshness !== 'fresh' || value.bundleRevisionSha256 !== null && value.fetchedAtMillis !== null)
}
function bundleKey(value: AdvisoryBundleProvenance): string {
  const evidence = value.provenance
  return JSON.stringify([value.ecosystem, evidence.source, evidence.bundleRevisionSha256, evidence.fetchedAtMillis, evidence.freshness])
}
function bundles(value: unknown): value is AdvisoryBundleProvenance[] {
  if (!list(value, LIMIT.insights, (item) => fields(item) && ecosystem(item.ecosystem) && provenance(item.provenance))) return false
  const keys = (value as AdvisoryBundleProvenance[]).map(bundleKey)
  return new Set(keys).size === keys.length
}
function identifier(value: unknown): boolean {
  return fields(value) && text(value.primary, LIMIT.name)
    && list(value.aliases, LIMIT.aliases, (item) => text(item, LIMIT.name))
}
function finding(value: unknown): boolean {
  return fields(value) && identifier(value.identifier)
    && list(value.affectedRanges, LIMIT.ranges, (item) => fields(item)
      && ['semver', 'ecosystem'].includes(String(item.kind))
      && text(item.introduced, LIMIT.version) && optionalText(item.fixed, LIMIT.version)
      && optionalText(item.lastAffected, LIMIT.version) && optionalText(item.limit, LIMIT.version)
      && (item.fixed === null || item.lastAffected === null))
    && list(value.affectedVersions, LIMIT.affectedVersions, (item) => text(item, LIMIT.version))
    && list(value.fixedVersions, LIMIT.ranges, (item) => text(item, LIMIT.version))
    && fields(value.severity) && (value.severity.kind === 'unavailable'
      || value.severity.kind === 'known' && text(value.severity.vector, LIMIT.summary)
      && ['cvss3', 'cvss4', 'ecosystemSpecific'].includes(String(value.severity.scale)))
    && text(value.summary, LIMIT.summary, true) && text(value.sourceLicence, LIMIT.summary, true)
    && list(value.links, LIMIT.links, (item) => text(item, LIMIT.url)) && typeof value.withdrawn === 'boolean'
}
function insight(value: unknown): value is DependencyInsight {
  if (!fields(value) || !identity(value.identity) || !fields(value.declared)
    || !text(value.declared.raw, LIMIT.version, true) || !span(value.declared.span)
    || !['exact', 'caret', 'tilde', 'range', 'wildcard', 'workspace', 'inherited', 'unparsed'].includes(String(value.declared.kind))
    || !(value.resolved === null || fields(value.resolved) && text(value.resolved.version, LIMIT.version)
      && span(value.resolved.span) && text(value.resolved.lockfilePath, LIMIT.path))
    || !['resolved', 'unresolved', 'unsupportedSource', 'lockfileMissing', 'lockfileMalformed'].includes(String(value.resolutionState))
    || !optionalText(value.unsupportedReason, LIMIT.summary)
    || !(value.failureReason === null || fields(value.failureReason)
      && value.failureReason.kind === 'rejectedAdvisoryRecords'
      && list(value.failureReason.identifiers, LIMIT.findings, (item) => text(item, LIMIT.name))
      && value.failureReason.identifiers.length > 0)
    || !list(value.findings, LIMIT.findings, finding) || !fields(value.releases)
    || !optionalText(value.releases.latestWithinConstraint, LIMIT.version)
    || !optionalText(value.releases.latestStableOverall, LIMIT.version)
    || typeof value.releases.majorUpgrade !== 'boolean'
    || !['known', 'unknown', 'offline', 'unsupported'].includes(String(value.releases.state))
    || !provenance(value.provenance) || !fields(value.provenance)
    || !['clear', 'vulnerable', 'unknown', 'unsupported', 'stale', 'offline', 'failed'].includes(String(value.status))) return false
  if (value.failureReason !== null && value.status !== 'failed') return false
  if (value.releases.state === 'known') {
    if (value.releases.latestStableOverall === null || value.resolved === null
      || value.identity.source !== 'registry') return false
  } else if (value.releases.latestWithinConstraint !== null || value.releases.latestStableOverall !== null
    || value.releases.majorUpgrade) return false
  return value.status !== 'clear' || value.provenance.freshness === 'fresh'
    && value.resolutionState === 'resolved' && value.resolved !== null
    && value.identity.source === 'registry' && value.findings.length === 0
}
function scope(value: unknown): value is DependencyAnalysisScope {
  return fields(value) && text(value.selectionId, LIMIT.selectionId) && /^[A-Za-z0-9_-]+$/.test(value.selectionId)
    && count(value.generation) && value.generation > 0 && value.generation <= LIMIT.generation
    && text(value.headRevision, LIMIT.revision) && optionalText(value.baseRevision, LIMIT.revision)
    && list(value.ecosystems, LIMIT.ecosystems, ecosystem)
    && new Set(value.ecosystems).size === value.ecosystems.length
}
function report(value: unknown): value is DependencyInsightReport {
  if (!fields(value) || value.schemaVersion !== DEPENDENCY_INSIGHTS_SCHEMA_VERSION || !scope(value.scope)
    || !Array.isArray(value.insights) || value.insights.length > LIMIT.insights || !value.insights.every(insight)
    || !bundles(value.provenance) || typeof value.truncated !== 'boolean') return false
  const coverage = new Set(value.provenance.map(bundleKey))
  const used = new Set<string>()
  for (const row of value.insights) {
    if (!value.scope.ecosystems.includes(row.identity.ecosystem)) return false
    const key = bundleKey({ ecosystem: row.identity.ecosystem, provenance: row.provenance })
    if (!coverage.has(key)) return false
    used.add(key)
  }
  return used.size === coverage.size
}
function comparison(value: unknown): value is DependencyComparison {
  return fields(value) && bundles(value.baseProvenance) && bundles(value.headProvenance)
    && list(value.introduced, LIMIT.insights, identifier)
    && list(value.fixed, LIMIT.insights, identifier) && list(value.unchanged, LIMIT.insights, identifier)
    && list(value.added, LIMIT.insights, identity) && list(value.removed, LIMIT.insights, identity)
    && list(value.incomparable, LIMIT.insights, identity)
}
function ecosystemCount(value: unknown): value is EcosystemAdvisoryCount {
  return fields(value) && ecosystem(value.ecosystem) && count(value.count)
}
function corpus(value: unknown): value is AdvisoryCorpusStatus {
  if (!fields(value) || !fields(value.provenance) || !provenance(value.provenance) || !count(value.recordCount)
    || !count(value.occupiedBytes) || !count(value.budgetBytes) || value.occupiedBytes > value.budgetBytes
    || !Array.isArray(value.countsByEcosystem) || value.countsByEcosystem.length > LIMIT.ecosystems
    || !value.countsByEcosystem.every(ecosystemCount)) return false
  const counts = value.countsByEcosystem
  return new Set(counts.map((item) => item.ecosystem)).size === counts.length
    && counts.reduce((total, item) => total + item.count, 0) === value.recordCount
    && (value.provenance.freshness !== 'fresh' || counts.every((item) => item.count > 0))
    && (value.recordCount !== 0 || value.provenance.freshness === 'absent')
}
function syncOutcome(value: unknown): value is AdvisoryCorpusSyncOutcome {
  if (!fields(value) || !corpus(value.status)
    || !list(value.ecosystems, LIMIT.ecosystems, item => fields(item) && ecosystem(item.ecosystem)
      && corpus(item.status) && item.status.countsByEcosystem.length === 1
      && item.status.countsByEcosystem[0]?.ecosystem === item.ecosystem)
    || !list(value.imported, LIMIT.ecosystems, ecosystem)
    || !list(value.failures, LIMIT.ecosystems, item => fields(item) && ecosystem(item.ecosystem)
      && CORPUS_SYNC_FAILURE_REASONS.some(reason => reason === item.reason) && text(item.message, LIMIT.summary))) return false
  const outcomes = value.ecosystems as AdvisoryCorpusSyncOutcome['ecosystems']
  const imported = value.imported as Ecosystem[]
  const failures = value.failures as AdvisoryCorpusSyncOutcome['failures']
  const keys = outcomes.map(item => item.ecosystem)
  return imported.length > 0 && new Set(keys).size === keys.length
    && new Set(imported).size === imported.length
    && new Set(failures.map(item => item.ecosystem)).size === failures.length
    && imported.every(item => outcomes.some(row => row.ecosystem === item && row.status.provenance.freshness === 'fresh')
      && !failures.some(failure => failure.ecosystem === item))
    && failures.every(item => keys.includes(item.ecosystem))
    && imported.length + failures.length === keys.length
    && value.status.countsByEcosystem.length === keys.length
    && value.status.countsByEcosystem.every(item => outcomes.some(row => row.ecosystem === item.ecosystem
      && row.status.recordCount === item.count))
}
function syncOutcomeForRequest(expected: readonly Ecosystem[]): (value: unknown) => value is AdvisoryCorpusSyncOutcome {
  return (value): value is AdvisoryCorpusSyncOutcome => syncOutcome(value)
    && value.ecosystems.length === expected.length
    && value.ecosystems.every(item => expected.includes(item.ecosystem))
}
export class DependencyInsightsApiError extends IpcApiError {}
export interface DependencyRepositoryTarget { repoPath: string | null; review: WorkspaceReview | null }
type DependencyRepositoryInput = DependencyRepositoryTarget | string

function repositoryTarget(input: DependencyRepositoryInput): DependencyRepositoryTarget {
  if (typeof input === 'string') return { repoPath: input, review: null }
  const review = input.review
  return {
    repoPath: input.repoPath,
    review: review === null ? null : {
      connectionId: review.connectionId,
      remoteId: review.remoteId,
      fullPath: review.fullPath,
      number: review.number,
    },
  }
}
function validated<T>(value: unknown, guard: (candidate: unknown) => candidate is T): T {
  if (!guard(value)) throw new DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_DETAIL_COPY.invalidPayload })
  return value
}
function requestedScope(value: DependencyAnalysisScope): DependencyAnalysisScope {
  validated(value, scope)
  return { ...value, ecosystems: [...value.ecosystems] }
}
function selectedReport(value: unknown, expected: DependencyAnalysisScope): DependencyInsightReport {
  const result = validated(value, report)
  const actual = result.scope
  if (actual.selectionId !== expected.selectionId || actual.generation !== expected.generation
    || actual.headRevision !== expected.headRevision || actual.baseRevision !== expected.baseRevision
    || actual.ecosystems.join() !== expected.ecosystems.join()) {
    throw new DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_DETAIL_COPY.identityMismatch })
  }
  return result
}
export async function analyzeDependencies(target: DependencyRepositoryInput, analysisScope: DependencyAnalysisScope): Promise<DependencyInsightReport> {
  const requested = requestedScope(analysisScope)
  return selectedReport(unwrapIpc(await commands.analyzeDependencies(repositoryTarget(target), requested), DependencyInsightsApiError), requested)
}
export async function getDependencyInsight(target: DependencyRepositoryInput, analysisScope: DependencyAnalysisScope, selector: DependencyInsightSelector): Promise<DependencyInsight> {
  const requested = requestedScope(analysisScope)
  if (!identity(selector.identity) || !optionalText(selector.version, LIMIT.version)) {
    throw new DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_DETAIL_COPY.invalidPayload })
  }
  const selection = { identity: { ...selector.identity }, version: selector.version }
  const result = validated(unwrapIpc(await commands.getDependencyInsight(repositoryTarget(target), requested, selection), DependencyInsightsApiError), insight)
  const selected = selection.identity
  const actual = result.identity
  if (actual.ecosystem !== selected.ecosystem || actual.name !== selected.name || actual.aliasOf !== selected.aliasOf
    || actual.source !== selected.source || actual.manifestPath !== selected.manifestPath || actual.workspaceRoot !== selected.workspaceRoot
    || (result.resolved?.version ?? null) !== selection.version) {
    throw new DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_DETAIL_COPY.identityMismatch })
  }
  return result
}
export async function compareDependencies(target: DependencyRepositoryInput, analysisScope: DependencyAnalysisScope): Promise<DependencyComparison> {
  const requested = requestedScope(analysisScope)
  const result = validated(unwrapIpc(await commands.compareDependencies(repositoryTarget(target), requested), DependencyInsightsApiError), comparison)
  if ([...result.baseProvenance, ...result.headProvenance, ...result.added, ...result.removed, ...result.incomparable]
    .some(item => !requested.ecosystems.includes(item.ecosystem))) {
    throw new DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_DETAIL_COPY.invalidPayload })
  }
  return result
}
export async function getAdvisoryCorpusStatus(): Promise<AdvisoryCorpusStatus> {
  return validated(unwrapIpc(await commands.getAdvisoryCorpusStatus(), DependencyInsightsApiError), corpus)
}
export function validateScheduledCorpusSnapshot(value: unknown): ScheduledCorpusSnapshot {
  return validated(value, (candidate): candidate is ScheduledCorpusSnapshot =>
    fields(candidate) && count(candidate.generation) && candidate.generation > 0
    && (candidate.outcome === null && fields(candidate.error)
      && text(candidate.error.code, LIMIT.summary) && text(candidate.error.message, LIMIT.summary, true)
      || candidate.error === null && syncOutcome(candidate.outcome)))
}
export async function getScheduledAdvisoryCorpusStatus(): Promise<ScheduledCorpusSnapshot | null> {
  const value = unwrapIpc(await commands.getScheduledAdvisoryCorpusStatus(), DependencyInsightsApiError)
  return value === null ? null : validateScheduledCorpusSnapshot(value)
}
export async function syncAdvisoryCorpus(request: SyncAdvisoryCorpusRequest): Promise<AdvisoryCorpusSyncOutcome> {
  const selected = { ...request, ecosystems: [...request.ecosystems] }
  if (selected.ecosystems.length > LIMIT.ecosystems
    || new Set(selected.ecosystems).size !== selected.ecosystems.length
    || !selected.ecosystems.every(ecosystem)) {
    throw new DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_DETAIL_COPY.invalidPayload })
  }
  return validated(unwrapIpc(await commands.syncAdvisoryCorpus(selected), DependencyInsightsApiError), syncOutcomeForRequest(selected.ecosystems))
}
export async function scanDependenciesOnline(target: DependencyRepositoryInput, analysisScope: DependencyAnalysisScope, visible: readonly DependencyInsightSelector[]): Promise<DependencyInsightReport> {
  const requested = requestedScope(analysisScope)
  if (!list(visible, DEPENDENCY_ONLINE_SCAN_ROW_LIMIT, (item) => fields(item) && identity(item.identity) && optionalText(item.version, LIMIT.version))) {
    throw new DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_DETAIL_COPY.invalidPayload })
  }
  const selected = visible.map(item => ({ identity: { ...item.identity }, version: item.version }))
  const keys = selected.map(item => JSON.stringify([item.identity, item.version]))
  if (new Set(keys).size !== keys.length) {
    throw new DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_DETAIL_COPY.invalidPayload })
  }
  return selectedReport(unwrapIpc(await commands.scanDependenciesOnline(repositoryTarget(target), requested, selected), DependencyInsightsApiError), requested)
}
