import { ISSUE_HOVER, ISSUE_HOVER_COPY } from '@/constants/issueHover'
import type { RepositoryTrackerBinding } from '@/types/generated/bindings'

export interface ParsedIssueReference { kind: 'tracker' | 'provider' | 'mergeRequest'; issueId: string; repository: string | null; start: number; end: number }
export interface IssueReference extends ParsedIssueReference { connectionId: string }
export interface IssueProviderContext { connectionId: string; fullPath: string }
export function referenceMatchesRepository(repository: string | null, fullPath: string): boolean {
  if (repository === null) return true
  const candidate = repository.toLowerCase()
  const target = fullPath.toLowerCase()
  return candidate === target || candidate.endsWith(`/${target}`)
}
const TRACKER_PATTERN = /(?<![A-Za-z0-9_])([A-Za-z][A-Za-z0-9_]*)-([0-9]+)(?![A-Za-z0-9_])/g
const QUALIFIED_PATTERN = /(?<![A-Za-z0-9_])([A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.-]+)+)([#!])([0-9]+)(?![A-Za-z0-9_])/g
const NUMBER_PATTERN = /(?<![A-Za-z0-9_])([#!])([0-9]+)(?![A-Za-z0-9_])/g
const BRANCH_NUMBER_PATTERN = /(?:^|[/-])([0-9]+)(?=$|[/-])/g

export function parseIssueReferences(text: string): ParsedIssueReference[] {
  const found: ParsedIssueReference[] = []
  for (const match of text.matchAll(TRACKER_PATTERN)) {
    if (match[1] === 'issue' && text[match.index + match[0].length] === '-') continue
    if (match[1].length > ISSUE_HOVER.maxPrefixBytes || match[2].length > ISSUE_HOVER.maxIssueNumberDigits) continue
    found.push({ kind: 'tracker', issueId: `${match[1].toUpperCase()}-${match[2]}`, repository: null, start: match.index, end: match.index + match[0].length })
  }
  for (const match of text.matchAll(QUALIFIED_PATTERN)) {
    if (match[3].length > ISSUE_HOVER.maxIssueNumberDigits) continue
    found.push({ kind: match[2] === '!' ? 'mergeRequest' : 'provider', issueId: `${match[2]}${match[3]}`, repository: match[1], start: match.index, end: match.index + match[0].length })
  }
  for (const match of text.matchAll(NUMBER_PATTERN)) {
    if (match[2].length > ISSUE_HOVER.maxIssueNumberDigits) continue
    const start = match.index
    if (found.some(reference => reference.start <= start && reference.end > start)) continue
    found.push({ kind: match[1] === '!' ? 'mergeRequest' : 'provider', issueId: `${match[1]}${match[2]}`, repository: null, start, end: start + match[0].length })
  }
  for (const match of text.matchAll(BRANCH_NUMBER_PATTERN)) {
    const number = match[1]
    if (number.length > ISSUE_HOVER.maxIssueNumberDigits) continue
    const start = match.index + match[0].indexOf(number)
    if (found.some(reference => reference.start <= start && reference.end > start)) continue
    found.push({ kind: 'provider', issueId: `#${number}`, repository: null, start, end: start + number.length })
  }
  found.sort((a, b) => a.start - b.start || b.end - a.end)
  const distinct: ParsedIssueReference[] = []
  for (const reference of found) {
    if (distinct.length && reference.start < distinct[distinct.length - 1].end) continue
    distinct.push(reference)
  }
  return distinct
}

export function issueReferences(text: string, bindings: readonly Pick<RepositoryTrackerBinding, 'connectionId' | 'prefixes'>[], provider?: IssueProviderContext | null): IssueReference[] {
  const owners = new Map<string, string | null>()
  for (const binding of bindings) {
    if (!binding.connectionId.trim()) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
    for (const prefix of binding.prefixes) {
      const normalized = prefix.toUpperCase()
      const existing = owners.get(normalized)
      if (prefix.length > ISSUE_HOVER.maxPrefixBytes || !/^[A-Z][A-Z0-9_]*$/.test(prefix)) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
      owners.set(normalized, existing !== undefined && existing !== binding.connectionId ? null : binding.connectionId)
      if (owners.size > ISSUE_HOVER.maxPrefixes) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
    }
  }
  return parseIssueReferences(text).flatMap(reference => {
    if (reference.kind === 'tracker') {
      const owner = owners.get(reference.issueId.split('-')[0])
      return owner === undefined || owner === null ? [] : [{ ...reference, connectionId: owner }]
    }
    if (provider === undefined || provider === null) return []
    if (!referenceMatchesRepository(reference.repository, provider.fullPath)) return []
    if (reference.kind === 'mergeRequest') return []
    return [{ ...reference, connectionId: provider.connectionId }]
  })
}
