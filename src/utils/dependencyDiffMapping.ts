import { DEPENDENCY_DECORATION_LIMITS, DEPENDENCY_DIFF_LINE_LIMIT, DEPENDENCY_SOURCE_POSITION_BASE, dependencyLineKey, dependencySegments } from '@/constants/dependencyInsights'
import type { DecorationSpan, DependencyDecorations } from '@/constants/dependencyInsights'
import type { DependencyInsightReport, DiffHunk, DiffLine } from '@/types/generated/bindings'

export interface DependencyDiffMappingInput {
  repoPath: string | null
  headRevision: string | null
  path: string
  hunks: readonly DiffHunk[]
  expandedLines?: readonly DiffLine[]
}

function isWorkspaceInheritanceField(field: string): boolean {
  const match = /^(workspace|'workspace'|"(?:[^"\\]|\\.)*")\s*=\s*true$/.exec(field)
  if (match === null) return false
  const key = match[1]
  if (key === 'workspace' || key === "'workspace'") return true
  if (key === undefined) return false
  const decoded = key.slice(1, -1).replace(/\\(?:u([0-9a-fA-F]{4})|U([0-9a-fA-F]{8}))/g, (escape, short: string | undefined, long: string | undefined) => {
    const codePoint = Number.parseInt(short ?? long ?? '', 16)
    return codePoint <= 0x10ffff && (codePoint < 0xd800 || codePoint > 0xdfff)
      ? String.fromCodePoint(codePoint) : escape
  })
  return decoded === 'workspace'
}

function hasWorkspaceInheritanceField(declaration: string): boolean {
  if (!declaration.startsWith('{') || !declaration.endsWith('}')) return false
  const fields: string[] = []
  const nesting: string[] = []
  let quote: '"' | "'" | null = null
  let escaped = false
  let fieldStart = 1
  for (let index = fieldStart; index < declaration.length - 1; index += 1) {
    const character = declaration[index]
    if (quote !== null) {
      if (quote === '"' && escaped) escaped = false
      else if (quote === '"' && character === '\\') escaped = true
      else if (character === quote) quote = null
      continue
    }
    if (character === '"' || character === "'") quote = character
    else if (character === '{' || character === '[') nesting.push(character)
    else if (character === '}' || character === ']') {
      const opening = nesting.pop()
      if (opening !== (character === '}' ? '{' : '[')) return false
    } else if (character === ',' && nesting.length === 0) {
      fields.push(declaration.slice(fieldStart, index).trim())
      fieldStart = index + 1
    }
  }
  if (quote !== null || nesting.length !== 0) return false
  fields.push(declaration.slice(fieldStart, -1).trim())
  return fields.some(isWorkspaceInheritanceField)
}

function matchesConstraint(token: string, constraint: string, ecosystem: string, inherited: boolean): boolean {
  if (ecosystem === 'cratesIo' && inherited) {
    const declaration = token.trim()
    return declaration === 'true' || isWorkspaceInheritanceField(declaration)
      || hasWorkspaceInheritanceField(declaration)
  }
  if (token === constraint || token === JSON.stringify(constraint) || token === `'${constraint}'`) return true
  if (ecosystem !== 'npm') return false
  try {
    const decoded: unknown = JSON.parse(`"${token}"`)
    return decoded === constraint
  } catch {
    return false
  }
}

export function mapDependencyDiff(data: DependencyInsightReport | null, input: DependencyDiffMappingInput, syncRefused: boolean): {
  decorations: DependencyDecorations | undefined
  incomplete: boolean
} {
  const result = new Map<string, DecorationSpan[]>()
  if (data === null) return { decorations: undefined, incomplete: false }
  if (input.hunks.length > DEPENDENCY_DIFF_LINE_LIMIT) return { decorations: undefined, incomplete: true }
  const lines: DiffLine[] = []
  for (const hunk of input.hunks) {
    if (lines.length + hunk.lines.length > DEPENDENCY_DIFF_LINE_LIMIT) return { decorations: undefined, incomplete: true }
    for (const line of hunk.lines) lines.push(line)
  }
  const expandedLines = input.expandedLines ?? []
  if (lines.length + expandedLines.length > DEPENDENCY_DIFF_LINE_LIMIT) return { decorations: undefined, incomplete: true }
  for (const line of expandedLines) lines.push(line)
  const byNumber = new Map(lines.filter(line => line.origin !== 'deletion').map(line => [line.newLineno, line]))
  let incomplete = false
  for (const insight of data.insights) {
    const manifest = insight.identity.manifestPath === input.path
    if (!manifest && insight.resolved?.lockfilePath !== input.path) continue
    const span = manifest ? insight.declared.span : insight.resolved?.span ?? null
    const sourceText = manifest ? insight.declared.raw : insight.resolved?.version
    if (span === null) { incomplete = true; continue }
    const line = byNumber.get(span.line)
    if (line === undefined) continue
    const key = dependencyLineKey(line)
    const spans = result.get(key) ?? []
    const decoration: DecorationSpan = {
      span, lineByteStart: span.byteStart - span.column + DEPENDENCY_SOURCE_POSITION_BASE,
      content: line.content, identity: insight.identity, version: insight.resolved?.version ?? null,
      status: syncRefused ? 'failed' : data.truncated ? 'unknown' : insight.status,
      freshness: insight.provenance.freshness,
    }
    if (span.column < DEPENDENCY_SOURCE_POSITION_BASE || spans.length >= DEPENDENCY_DECORATION_LIMITS.spansPerLine) {
      incomplete = true
      continue
    }
    const segments = dependencySegments(line, new Map([[key, [decoration]]]))
    const token = segments?.find(segment => segment.decoration !== null)?.text
    if (token === undefined || sourceText === undefined || !matchesConstraint(
      token, sourceText, insight.identity.ecosystem, manifest && insight.declared.kind === 'inherited',
    )) {
      incomplete = true
      continue
    }
    spans.push(decoration)
    result.set(key, spans)
  }
  for (const line of lines) {
    const key = dependencyLineKey(line)
    const spans = result.get(key)
    if (spans === undefined) continue
    spans.sort((left, right) => left.span.byteStart - right.span.byteStart)
    if (dependencySegments(line, result) === null) { result.delete(key); incomplete = true }
  }
  const decorations: DependencyDecorations | undefined = result.size === 0 ? undefined : result
  return { decorations, incomplete }
}
