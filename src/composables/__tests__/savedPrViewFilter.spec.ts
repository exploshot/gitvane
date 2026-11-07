import { describe, expect, it } from 'vitest'

import {
  savedPrViewClauseForField,
  savedPrViewClauseToQuery,
  savedPrViewDraftToQuery,
  savedPrViewQueryToDraft,
} from '@/composables/savedPrViewFilter'
import { SAVED_PR_VIEW_REPOSITORY_FIELD } from '@/constants/savedPrViews'

const repositoryClause = (values: string[], negated = false) => ({ field: SAVED_PR_VIEW_REPOSITORY_FIELD, value: '', values, negated })

describe('saved PR view repository clause', () => {
  it('serialises one repository as a single predicate and several as an OR', () => {
    expect(savedPrViewClauseToQuery(repositoryClause(['repo-a']))).toEqual({ repoIdEquals: 'repo-a' })
    expect(savedPrViewClauseToQuery(repositoryClause(['repo-a', 'repo-b', 'repo-a']))).toEqual({
      or: [{ repoIdEquals: 'repo-a' }, { repoIdEquals: 'repo-b' }],
    })
  })

  it('refuses a repository clause with no selection', () => {
    expect(savedPrViewClauseToQuery(repositoryClause([]))).toBeNull()
    expect(savedPrViewClauseToQuery(repositoryClause(['  ']))).toBeNull()
    expect(savedPrViewDraftToQuery([repositoryClause([])])).toBeNull()
  })

  it('negates the whole OR group and combines it with other clauses', () => {
    const query = savedPrViewDraftToQuery([repositoryClause(['repo-a', 'repo-b'], true), { field: 'author', value: 'ada' }])
    expect(query).toEqual({ and: [{ not: { or: [{ repoIdEquals: 'repo-a' }, { repoIdEquals: 'repo-b' }] } }, { author: 'ada' }] })
    const draft = query === null ? null : savedPrViewQueryToDraft(query)
    expect(draft?.clauses).toEqual([repositoryClause(['repo-a', 'repo-b'], true), { field: 'author', value: 'ada', negated: false }])
  })

  it('reads a top-level OR of repository ids as one multi-select clause', () => {
    const draft = savedPrViewQueryToDraft({ or: [{ repoIdEquals: 'repo-a' }, { repoIdEquals: 'repo-b' }] })
    expect(draft).toEqual({ operator: 'and', clauses: [repositoryClause(['repo-a', 'repo-b'])] })
    expect(draft === null ? null : savedPrViewDraftToQuery(draft.clauses, draft.operator)).toEqual({
      or: [{ repoIdEquals: 'repo-a' }, { repoIdEquals: 'repo-b' }],
    })
  })

  it('starts a repository clause with an empty selection', () => {
    expect(savedPrViewClauseForField(SAVED_PR_VIEW_REPOSITORY_FIELD, false).values ?? []).toEqual([])
  })
})
