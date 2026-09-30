import { describe, expect, it } from 'vitest'
import type { PrQuery } from '@/types/generated/bindings'

import {
  savedPrViewDraftToQuery,
  savedPrViewPredicateLabel,
  savedPrViewQueryToDraft,
} from '@/composables/savedPrViewFilter'
import {
  mergeSavedPrViewEntries,
  moveSavedPrViewId,
  savedPrViewOrderedIds,
} from '@/composables/savedPrViewOrder'
import {
  customView,
  ownedIdsOf,
  rejectedPreset,
  savedPrViewPage,
} from '@/tests/support/savedPrViewFixtures'

describe('savedPrViewOrder', () => {
  it('interleaves rejected rows with evaluable rows in sortOrder position', () => {
    const page = savedPrViewPage({
      views: [customView({ id: 'custom-early', sortOrder: 1 })],
      rejected: [rejectedPreset(0), rejectedPreset(2)],
    })
    const owned = ownedIdsOf(page)
    expect(owned).toHaveLength(3)

    const entries = mergeSavedPrViewEntries(page.views, page.rejected)

    expect(entries).toHaveLength(owned.length)
    expect(savedPrViewOrderedIds(entries)).toEqual(['preset-0', 'custom-early', 'preset-2'])
    expect(entries.map(entry => entry.kind)).toEqual(['rejected', 'evaluable', 'rejected'])
  })

  it('breaks a sortOrder tie by id so the order is total', () => {
    const entries = mergeSavedPrViewEntries(
      [customView({ id: 'b', sortOrder: 7 }), customView({ id: 'a', sortOrder: 7 })],
      [],
    )
    expect(entries).toHaveLength(2)
    expect(savedPrViewOrderedIds(entries)).toEqual(['a', 'b'])
  })

  it('moves an id without dropping any other owned id', () => {
    const page = savedPrViewPage()
    const entries = mergeSavedPrViewEntries(page.views, page.rejected)
    const before = savedPrViewOrderedIds(entries)
    expect(before).toHaveLength(ownedIdsOf(page).length)

    const moved = moveSavedPrViewId(before, 'custom-1', -1)

    expect(moved).not.toBeNull()
    expect(moved).toHaveLength(before.length)
    expect(new Set(moved ?? [])).toEqual(new Set(before))
    expect(moved?.indexOf('custom-1')).toBe(before.indexOf('custom-1') - 1)
  })

  it('refuses a move off either end and an unknown id', () => {
    const order = ['a', 'b', 'c']
    expect(moveSavedPrViewId(order, 'a', -1)).toBeNull()
    expect(moveSavedPrViewId(order, 'c', 1)).toBeNull()
    expect(moveSavedPrViewId(order, 'missing', 1)).toBeNull()
  })
})

describe('savedPrViewFilter', () => {
  it('round-trips every shipped default predicate', () => {
    const defaults: PrQuery[] = [
      { and: [{ state: 'open' }, { assignee: 'octocat' }] },
      { and: [{ state: 'open' }, { reviewRequested: 'octocat' }] },
      { and: [{ state: 'open' }, { ciStatus: 'failure' }] },
      { and: [{ state: 'open' }, { stackedOnMyBranches: 'octocat' }] },
    ]
    expect(defaults.length).toBe(4)
    for (const filter of defaults) {
      const draft = savedPrViewQueryToDraft(filter)
      expect(draft).not.toBeNull()
      expect(draft === null ? null : savedPrViewDraftToQuery(draft.clauses, draft.operator)).toEqual(filter)
    }
  })

  it('round-trips a builder draft through the wire filter', () => {
    const draft = [
      { field: 'state' as const, value: 'open' },
      { field: 'author' as const, value: 'ada' },
    ]
    const query = savedPrViewDraftToQuery(draft)
    expect(query).toEqual({ and: [{ state: 'open' }, { author: 'ada' }] })
    expect(query === null ? null : savedPrViewQueryToDraft(query)).toEqual({ operator: 'and', clauses: draft.map(clause => ({ ...clause, negated: false })) })
  })

  it('refuses an empty draft and round-trips supported logical and repository predicates', () => {
    expect(savedPrViewDraftToQuery([{ field: 'author', value: '  ' }])).toBeNull()
    expect(savedPrViewDraftToQuery([])).toBeNull()
    const logical: PrQuery = { or: [{ not: { repoIdEquals: 'repo-1' } }, { assignee: 'ada' }] }
    const draft = savedPrViewQueryToDraft(logical)
    expect(draft).not.toBeNull()
    expect(draft === null ? null : savedPrViewDraftToQuery(draft.clauses, draft.operator)).toEqual(logical)
    expect(savedPrViewQueryToDraft({ not: { and: [{ state: 'open' }, { author: 'ada' }] } })).toBeNull()
  })

  it('renders only predicate names it knows and never echoes an unknown one', () => {
    expect(savedPrViewPredicateLabel({ kind: 'unsupportedPredicate', predicate: 'ci_status' })).toBe('CI status')
    expect(savedPrViewPredicateLabel({ kind: 'unsupportedPredicate', predicate: '<img onerror=1>' })).toBeNull()
    expect(savedPrViewPredicateLabel({ kind: 'undecodable', detail: 'boom' })).toBeNull()
  })
})
