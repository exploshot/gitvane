import { ISSUE_HOVER, ISSUE_HOVER_COPY } from '@/constants/issueHover'
import type { RepositoryTrackerBinding } from '@/types/generated/bindings'

export interface IssueReference { connectionId: string; issueId: string; start: number; end: number }
export function issueReferences(text: string, bindings: readonly Pick<RepositoryTrackerBinding, 'connectionId' | 'prefixes'>[]): IssueReference[] {
  const owners = new Map<string, string>()
  for (const binding of bindings) {
    if (!binding.connectionId.trim()) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
    for (const prefix of binding.prefixes) {
      const existing = owners.get(prefix)
      if (prefix.length > ISSUE_HOVER.maxPrefixBytes || !/^[A-Z][A-Z0-9_]*$/.test(prefix) || (existing !== undefined && existing !== binding.connectionId)) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
      owners.set(prefix, binding.connectionId)
      if (owners.size > ISSUE_HOVER.maxPrefixes) throw new RangeError(ISSUE_HOVER_COPY.invalidConfig)
    }
  }
  const references: IssueReference[] = []
  for (const match of text.matchAll(/\b([A-Z][A-Z0-9_]*)-([0-9]+)\b/g)) {
    const owner = owners.get(match[1])
    if (owner === undefined || match[2].length > ISSUE_HOVER.maxIssueNumberDigits) continue
    references.push({ connectionId: owner, issueId: match[0], start: match.index, end: match.index + match[0].length })
  }
  return references
}
