import {
  SAVED_PR_VIEW_PREDICATE_COPY,
  SAVED_PR_VIEW_STATE_OPTIONS,
} from '@/constants/savedPrViews'
import type { SavedPrViewClauseField } from '@/constants/savedPrViews'
import type { PrQuery, PrQueryState, SavedPrViewRejectionReason } from '@/types/generated/bindings'

export interface SavedPrViewDraftClause {
  field: SavedPrViewClauseField
  value: string
}

function clausesOf(filter: PrQuery): readonly PrQuery[] {
  return 'and' in filter ? filter.and : [filter]
}

export function isPrQueryState(value: string): value is PrQueryState {
  return SAVED_PR_VIEW_STATE_OPTIONS.some(option => option.id === value)
}

export function savedPrViewClauseToQuery(clause: SavedPrViewDraftClause): PrQuery | null {
  const value = clause.value.trim()
  if (value.length === 0) return null
  switch (clause.field) {
    case 'state':
      return isPrQueryState(value) ? { state: value } : null
    case 'author':
      return { author: value }
    case 'label':
      return { label: value }
    case 'titleContains':
      return { titleContains: value }
    case 'repoPattern':
      return { repoPattern: value }
    case 'headOidEquals':
      return { headOidEquals: value }
    case 'assignee': return { assignee: value }
    case 'reviewRequested': return { reviewRequested: value }
    case 'ciStatus': return { ciStatus: value }
    case 'hasConflict': return value === 'true' || value === 'false' ? { hasConflict: value === 'true' } : null
    case 'isStacked': return value === 'true' || value === 'false' ? { isStacked: value === 'true' } : null
  }
}

export function savedPrViewDraftToQuery(
  clauses: readonly SavedPrViewDraftClause[],
): PrQuery | null {
  const built: PrQuery[] = []
  for (const clause of clauses) {
    const query = savedPrViewClauseToQuery(clause)
    if (query === null) return null
    built.push(query)
  }
  const first = built.at(0)
  if (first === undefined) return null
  return built.length === 1 ? first : { and: built }
}

function draftClauseOf(clause: PrQuery): SavedPrViewDraftClause | null {
  if ('state' in clause) return { field: 'state', value: clause.state }
  if ('author' in clause) return { field: 'author', value: clause.author }
  if ('label' in clause) return { field: 'label', value: clause.label }
  if ('titleContains' in clause) return { field: 'titleContains', value: clause.titleContains }
  if ('repoPattern' in clause) return { field: 'repoPattern', value: clause.repoPattern }
  if ('headOidEquals' in clause) return { field: 'headOidEquals', value: clause.headOidEquals }
  if ('assignee' in clause) return { field: 'assignee', value: clause.assignee }
  if ('reviewRequested' in clause) return { field: 'reviewRequested', value: clause.reviewRequested }
  if ('ciStatus' in clause) return { field: 'ciStatus', value: clause.ciStatus }
  if ('hasConflict' in clause) return { field: 'hasConflict', value: String(clause.hasConflict) }
  if ('isStacked' in clause) return { field: 'isStacked', value: String(clause.isStacked) }
  return null
}

// A filter the builder cannot express round-trips to null so the editor
// refuses to overwrite it rather than silently dropping clauses.
export function savedPrViewQueryToDraft(filter: PrQuery): SavedPrViewDraftClause[] | null {
  if ('and' in filter && filter.and.length === 0) return null
  const draft: SavedPrViewDraftClause[] = []
  for (const clause of clausesOf(filter)) {
    const entry = draftClauseOf(clause)
    if (entry === null) return null
    draft.push(entry)
  }
  return draft
}

function isSupportedPredicateKey(
  key: string,
): key is keyof typeof SAVED_PR_VIEW_PREDICATE_COPY {
  return Object.prototype.hasOwnProperty.call(SAVED_PR_VIEW_PREDICATE_COPY, key)
}

export function savedPrViewPredicateLabel(reason: SavedPrViewRejectionReason): string | null {
  if (reason.kind !== 'unsupportedPredicate') return null
  if (!isSupportedPredicateKey(reason.predicate)) return null
  return SAVED_PR_VIEW_PREDICATE_COPY[reason.predicate]
}
