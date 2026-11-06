import {
  SAVED_PR_VIEW_CLAUSE_FIELDS,
  SAVED_PR_VIEW_COPY,
  SAVED_PR_VIEW_DEFAULT_BOOLEAN,
  SAVED_PR_VIEW_DEFAULT_CLAUSE_FIELD,
  SAVED_PR_VIEW_DEFAULT_STATE,
  SAVED_PR_VIEW_PREDICATE_COPY,
  SAVED_PR_VIEW_REPOSITORY_FIELD,
  SAVED_PR_VIEW_STATE_OPTIONS,
} from '@/constants/savedPrViews'
import type { SavedPrViewClauseField } from '@/constants/savedPrViews'
import type { PrQuery, PrQueryState, SavedPrViewRejectionDto, SavedPrViewRejectionReason } from '@/types/generated/bindings'

export interface SavedPrViewDraftClause {
  field: SavedPrViewClauseField
  value: string
  values?: string[]
  negated?: boolean
}

export interface SavedPrViewDraft {
  operator: 'and' | 'or'
  clauses: SavedPrViewDraftClause[]
}

export interface SavedPrViewRepairDraft extends SavedPrViewDraft {
  rejectedClauses: string[]
  rawMode: boolean
  rawQuery: string
}

export function savedPrViewClauseForField(field: SavedPrViewClauseField, negated: boolean | undefined): SavedPrViewDraftClause {
  switch (field) {
    case 'state': return { field, negated, value: SAVED_PR_VIEW_DEFAULT_STATE }
    case 'hasConflict':
    case 'isStacked': return { field, negated, value: SAVED_PR_VIEW_DEFAULT_BOOLEAN }
    case SAVED_PR_VIEW_REPOSITORY_FIELD: return { field, negated, value: '', values: [] }
    default: return { field, negated, value: '' }
  }
}

export function savedPrViewDefaultClause(): SavedPrViewDraftClause {
  return savedPrViewClauseForField(SAVED_PR_VIEW_DEFAULT_CLAUSE_FIELD, undefined)
}

export function isPrQueryState(value: string): value is PrQueryState {
  return SAVED_PR_VIEW_STATE_OPTIONS.some(option => option.id === value)
}

function repositoriesToQuery(values: readonly string[] | undefined): PrQuery | null {
  const ids = [...new Set((values ?? []).map(id => id.trim()).filter(id => id.length > 0))]
  const [first] = ids
  if (first === undefined) return null
  return ids.length === 1 ? { repoIdEquals: first } : { or: ids.map(id => ({ repoIdEquals: id })) }
}

export function savedPrViewClauseToQuery(clause: SavedPrViewDraftClause): PrQuery | null {
  const value = clause.value.trim()
  if (value.length === 0 && clause.field !== SAVED_PR_VIEW_REPOSITORY_FIELD) return null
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
    case 'repositories':
      return repositoriesToQuery(clause.values)
    case 'headOidEquals':
      return { headOidEquals: value }
    case 'assignee': return { assignee: value }
    case 'reviewRequested': return { reviewRequested: value }
    case 'ciStatus': return { ciStatus: value }
    case 'hasConflict': return value === 'true' || value === 'false' ? { hasConflict: value === 'true' } : null
    case 'isStacked': return value === 'true' || value === 'false' ? { isStacked: value === 'true' } : null
    case 'stackedOnMyBranches': return { stackedOnMyBranches: value }
  }
}

export function savedPrViewDraftToQuery(
  clauses: readonly SavedPrViewDraftClause[],
  operator: 'and' | 'or' = 'and',
): PrQuery | null {
  const built: PrQuery[] = []
  for (const clause of clauses) {
    const query = savedPrViewClauseToQuery(clause)
    if (query === null) return null
    built.push(clause.negated ? { not: query } : query)
  }
  const first = built.at(0)
  if (first === undefined) return null
  return built.length === 1 ? first : operator === 'or' ? { or: built } : { and: built }
}

function repositoryIdsOf(clause: PrQuery): string[] | null {
  if ('repoIdEquals' in clause) return [clause.repoIdEquals]
  if (!('or' in clause) || clause.or.length === 0) return null
  const ids: string[] = []
  for (const child of clause.or) {
    if (!('repoIdEquals' in child)) return null
    ids.push(child.repoIdEquals)
  }
  return ids
}

function draftClauseOf(clause: PrQuery): SavedPrViewDraftClause | null {
  const repositoryIds = repositoryIdsOf(clause)
  if (repositoryIds !== null) return { field: SAVED_PR_VIEW_REPOSITORY_FIELD, value: '', values: repositoryIds }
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
  if ('stackedOnMyBranches' in clause) return { field: 'stackedOnMyBranches', value: clause.stackedOnMyBranches }
  return null
}

export function savedPrViewQueryToDraft(filter: PrQuery): SavedPrViewDraft | null {
  const repositoryIds = 'or' in filter ? repositoryIdsOf(filter) : null
  if (repositoryIds !== null && repositoryIds.length > 1) {
    return { operator: 'and', clauses: [{ field: SAVED_PR_VIEW_REPOSITORY_FIELD, value: '', values: repositoryIds, negated: false }] }
  }
  const operator = 'or' in filter ? 'or' : 'and'
  const clauses = 'and' in filter ? filter.and : 'or' in filter ? filter.or : [filter]
  if (clauses.length === 0) return null
  const draft: SavedPrViewDraftClause[] = []
  for (const clause of clauses) {
    const negated = 'not' in clause
    const entry = draftClauseOf(negated ? clause.not : clause)
    if (entry === null) return null
    draft.push({ ...entry, negated })
  }
  return { operator, clauses: draft }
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

function recordOf(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value as Record<string, unknown> : null
}

function repairClause(input: unknown, rejectedField: string | null): SavedPrViewDraftClause | null {
  const outer = recordOf(input)
  if (outer === null) return null
  const negated = Object.keys(outer).length === 1 && 'not' in outer
  const clause = negated ? recordOf(outer.not) : outer
  if (clause === null || Object.keys(clause).length !== 1) return null
  const [field] = Object.keys(clause)
  if (field === rejectedField) return null
  const option = SAVED_PR_VIEW_CLAUSE_FIELDS.find(candidate => candidate.id === (field === 'repoIdEquals' ? SAVED_PR_VIEW_REPOSITORY_FIELD : field))
  if (option === undefined) return null
  const raw = clause[field]
  const value = typeof raw === 'boolean' ? String(raw) : raw
  if (typeof value !== 'string') return null
  const draft: SavedPrViewDraftClause = field === 'repoIdEquals'
    ? { field: SAVED_PR_VIEW_REPOSITORY_FIELD, value: '', values: [value], negated }
    : { field: option.id, value, negated }
  return savedPrViewClauseToQuery(draft) === null ? null : draft
}

export function savedPrViewRejectedToDraft(rejection: SavedPrViewRejectionDto): SavedPrViewRepairDraft {
  const rawQuery = rejection.filterJson ?? ''
  const rejectedClauses: string[] = []
  let parsed: unknown
  try {
    parsed = JSON.parse(rawQuery)
  } catch {
    return { operator: 'and', clauses: [], rejectedClauses: [SAVED_PR_VIEW_COPY.invalidClause], rawMode: true, rawQuery }
  }
  const root = recordOf(parsed)
  if (root === null) {
    return { operator: 'and', clauses: [], rejectedClauses: [SAVED_PR_VIEW_COPY.invalidClause], rawMode: true, rawQuery }
  }
  const operator = 'or' in root ? 'or' : 'and'
  const source = 'and' in root ? root.and : 'or' in root ? root.or : [root]
  if (!Array.isArray(source) || source.length === 0) {
    return { operator, clauses: [], rejectedClauses: [SAVED_PR_VIEW_COPY.invalidClause], rawMode: true, rawQuery }
  }
  const rejectedField = rejection.reason.kind === 'unsupportedPredicate'
    ? ({ ci_status: 'ciStatus', has_conflict: 'hasConflict', is_stacked: 'isStacked' } as Record<string, string>)[rejection.reason.predicate] ?? rejection.reason.predicate
    : null
  const clauses: SavedPrViewDraftClause[] = []
  for (const value of source) {
    const clause = repairClause(value, rejectedField)
    if (clause === null) rejectedClauses.push(SAVED_PR_VIEW_COPY.invalidClause)
    else clauses.push(clause)
  }
  if (rejectedClauses.length === 0) rejectedClauses.push(SAVED_PR_VIEW_COPY.invalidClause)
  return { operator, clauses, rejectedClauses, rawMode: false, rawQuery }
}
