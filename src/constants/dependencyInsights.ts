import type { DependencyInsightSettings, Ecosystem, AdvisoryFreshness, DependencyIdentity, DependencyInsightStatus, DiffLine, SourceSpan } from '@/types/generated/bindings'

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
