import { ISSUE_HOVER, ISSUE_HOVER_COPY } from '@/constants/issueHover'
import { ISSUE_WORK_BRANCH_PATTERN, ISSUE_WORK_BRANCH_PREFIX } from '@/constants/repositoryIssues'
import { branchShortName } from '@/composables/useBranchTargets'
import type { BranchRef, RepositoryTrackerBinding } from '@/types/generated/bindings'

export interface ParsedIssueReference { kind: 'tracker' | 'provider' | 'mergeRequest'; issueId: string; repository: string | null; start: number; end: number }
export interface IssueReference extends ParsedIssueReference { connectionId: string; connectionIds?: string[] }
export interface IssueProviderContext { connectionId: string; fullPath: string; kind?: 'gitHub' | 'gitLab' }
export type IssueBindingFailure = 'tooManyPrefixes' | 'invalidConfiguration'
export function sanitizeIssueBindings(input: unknown): { bindings: RepositoryTrackerBinding[]; failure: IssueBindingFailure | null } {
  if (!Array.isArray(input)) return { bindings: [], failure: 'invalidConfiguration' }
  const admitted = new Set<string>()
  const result: RepositoryTrackerBinding[] = []
  let failure: IssueBindingFailure | null = null
  for (const candidate of input) {
    if (candidate === null || typeof candidate !== 'object'
      || typeof candidate.repositoryPath !== 'string'
      || typeof candidate.connectionId !== 'string'
      || !candidate.connectionId.trim()
      || !Array.isArray(candidate.prefixes)) { failure = 'invalidConfiguration'; continue }
    const binding: RepositoryTrackerBinding = candidate
    const prefixes: string[] = []
    for (const prefix of binding.prefixes) {
      if (typeof prefix !== 'string' || prefix.length > ISSUE_HOVER.maxPrefixBytes || !/^[A-Z][A-Z0-9_]*$/.test(prefix)) { failure = 'invalidConfiguration'; continue }
      if (!admitted.has(prefix) && admitted.size >= ISSUE_HOVER.maxPrefixes) { failure = 'tooManyPrefixes'; continue }
      admitted.add(prefix)
      if (!prefixes.includes(prefix)) prefixes.push(prefix)
    }
    if (prefixes.length) result.push({ ...binding, prefixes })
  }
  return { bindings: result, failure }
}
export function referenceMatchesRepository(repository: string | null, fullPath: string): boolean {
  if (repository === null) return true
  const candidate = repository.toLowerCase()
  const target = fullPath.toLowerCase()
  return candidate === target
}
const TRACKER_PATTERN = /(?<![A-Za-z0-9_])([A-Za-z][A-Za-z0-9_]*)-([0-9]+)(?![A-Za-z0-9_])/g
const QUALIFIED_PATTERN = /(?<![A-Za-z0-9_])([A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.-]+)+)([#!])([0-9]+)(?![A-Za-z0-9_])/g
const NUMBER_PATTERN = /(?<![A-Za-z0-9_])([#!])([0-9]+)(?![A-Za-z0-9_])/g

export function issueWorkBranchName(id: string, slug: string): string | null {
  const issueId = id.startsWith('#') ? id.slice(1) : id
  if (!id.startsWith('#') && !id.includes('-')) return null
  if (id.startsWith('#') && !/^[1-9][0-9]*$/.test(issueId)) return null
  const name = `${ISSUE_WORK_BRANCH_PREFIX}${issueId}-${slug}`
  const match = ISSUE_WORK_BRANCH_PATTERN.exec(name)
  const digits = match?.[1].match(/[0-9]+$/)?.[0]
  return match?.[1] === issueId && digits !== undefined && digits.length <= ISSUE_HOVER.maxIssueNumberDigits ? name : null
}

export function parseIssueReferences(text: string): ParsedIssueReference[] {
  const scannedText = text.slice(0, ISSUE_HOVER.maxScanLength)
  const endsAtTruncatedWord = (end: number): boolean => end === scannedText.length && scannedText.length < text.length && /[A-Za-z0-9_]/.test(text[end])
  const found: ParsedIssueReference[] = []
  for (const match of scannedText.matchAll(TRACKER_PATTERN)) {
    if (match[1] === 'issue' && text[match.index + match[0].length] === '-') continue
    if (endsAtTruncatedWord(match.index + match[0].length)) continue
    if (match[1].length > ISSUE_HOVER.maxPrefixBytes || match[2].length > ISSUE_HOVER.maxIssueNumberDigits) continue
    found.push({ kind: 'tracker', issueId: `${match[1].toUpperCase()}-${match[2]}`, repository: null, start: match.index, end: match.index + match[0].length })
  }
  for (const match of scannedText.matchAll(QUALIFIED_PATTERN)) {
    if (endsAtTruncatedWord(match.index + match[0].length)) continue
    if (match[3].length > ISSUE_HOVER.maxIssueNumberDigits) continue
    found.push({ kind: match[2] === '!' ? 'mergeRequest' : 'provider', issueId: `${match[2]}${match[3]}`, repository: match[1], start: match.index, end: match.index + match[0].length })
  }
  for (const match of scannedText.matchAll(NUMBER_PATTERN)) {
    if (match[2].length > ISSUE_HOVER.maxIssueNumberDigits) continue
    const start = match.index
    if (endsAtTruncatedWord(start + match[0].length)) continue
    found.push({ kind: match[1] === '!' ? 'mergeRequest' : 'provider', issueId: `${match[1]}${match[2]}`, repository: null, start, end: start + match[0].length })
  }
  const branch = text.length <= ISSUE_HOVER.maxScanLength ? ISSUE_WORK_BRANCH_PATTERN.exec(scannedText) : null
  if (branch !== null && /^[0-9]+$/.test(branch[1]) && branch[1].length <= ISSUE_HOVER.maxIssueNumberDigits) {
    const start = ISSUE_WORK_BRANCH_PREFIX.length
    found.push({ kind: 'provider', issueId: `#${branch[1]}`, repository: null, start, end: start + branch[1].length })
  }
  found.sort((a, b) => a.start - b.start || b.end - a.end)
  const distinct: ParsedIssueReference[] = []
  for (const reference of found) {
    if (distinct.length && reference.start < distinct[distinct.length - 1].end) continue
    distinct.push(reference)
  }
  return distinct
}

export function parseBranchIssueReferences(branch: BranchRef): ParsedIssueReference[] {
  const shortName = branchShortName(branch)
  if (shortName === null) return []
  const offset = branch.name.length - shortName.length
  return parseIssueReferences(shortName).map(reference => ({
    ...reference, start: reference.start + offset, end: reference.end + offset,
  }))
}

function resolveIssueReferences(references: ParsedIssueReference[], bindings: readonly Pick<RepositoryTrackerBinding, 'connectionId' | 'prefixes'>[], provider?: IssueProviderContext | null): IssueReference[] {
  const owners = new Map<string, string[]>()
  for (const binding of bindings) {
    if (!binding.connectionId.trim()) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
    for (const prefix of binding.prefixes) {
      const normalized = prefix.toUpperCase()
      const existing = owners.get(normalized)
      if (prefix.length > ISSUE_HOVER.maxPrefixBytes || !/^[A-Z][A-Z0-9_]*$/.test(prefix)) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
      if (existing === undefined) owners.set(normalized, [binding.connectionId])
      else if (!existing.includes(binding.connectionId)) existing.push(binding.connectionId)
      if (owners.size > ISSUE_HOVER.maxPrefixes) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
    }
  }
  return references.flatMap(reference => {
    if (reference.kind === 'tracker') {
      const candidates = owners.get(reference.issueId.split('-')[0])
      const first = candidates?.[0]
      return first === undefined ? [] : [{ ...reference, connectionId: first, connectionIds: candidates }]
    }
    if (provider === undefined || provider === null) return []
    if (!referenceMatchesRepository(reference.repository, provider.fullPath)) return []
    if (reference.kind === 'mergeRequest' && provider.kind !== 'gitLab') return []
    return [{ ...reference, connectionId: provider.connectionId }]
  })
}

export function issueReferences(text: string, bindings: readonly Pick<RepositoryTrackerBinding, 'connectionId' | 'prefixes'>[], provider?: IssueProviderContext | null): IssueReference[] {
  return resolveIssueReferences(parseIssueReferences(text), bindings, provider)
}

export function branchIssueReferences(branch: BranchRef, bindings: readonly Pick<RepositoryTrackerBinding, 'connectionId' | 'prefixes'>[], provider?: IssueProviderContext | null): IssueReference[] {
  return resolveIssueReferences(parseBranchIssueReferences(branch), bindings, provider)
}
