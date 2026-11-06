import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcPrQueryClauseBuilder from '@/components/molecules/GcPrQueryClauseBuilder.vue'
import type { SavedPrViewDraftClause } from '@/composables/savedPrViewFilter'
import { SAVED_PR_VIEW_CLAUSE_FIELDS, SAVED_PR_VIEW_REPOSITORY_FIELD } from '@/constants/savedPrViews'

const NS = 'builder'
const repositories = [{ id: 'repo-a', label: 'acme/alpha' }, { id: 'repo-b', label: 'acme/beta' }]

enableAutoUnmount(afterEach)

interface PropsUpdater { setProps: (props: Record<string, unknown>) => Promise<void> }

function mountBuilder(clauses: SavedPrViewDraftClause[], known = repositories) {
  const updater: { target: PropsUpdater | null } = { target: null }
  const wrapper = mount(GcPrQueryClauseBuilder, {
    props: {
      namespace: NS,
      fields: SAVED_PR_VIEW_CLAUSE_FIELDS,
      repositories: known,
      operator: 'and',
      clauses,
      'onUpdate:clauses': (next: SavedPrViewDraftClause[]) => { void updater.target?.setProps({ clauses: next }) },
      'onUpdate:operator': (next: 'and' | 'or') => { void updater.target?.setProps({ operator: next }) },
    },
  })
  updater.target = wrapper
  return wrapper
}

describe('GcPrQueryClauseBuilder', () => {
  it('adds a default clause and removes a clause', async () => {
    const wrapperRef = mountBuilder([])
    await wrapperRef.get(`[data-ui="${NS}.add-clause"]`).trigger('click')
    expect(wrapperRef.findAll(`[data-ui="${NS}.clause"]`)).toHaveLength(1)
    await wrapperRef.get(`[data-ui="${NS}.clause.remove"]`).trigger('click')
    expect(wrapperRef.findAll(`[data-ui="${NS}.clause"]`)).toHaveLength(0)
  })

  it('switches a clause to the repository multi-select and records every ticked repository', async () => {
    const wrapperRef = mountBuilder([{ field: 'state', value: 'open' }])
    await wrapperRef.get(`[data-ui="${NS}.clause.field"]`).setValue(SAVED_PR_VIEW_REPOSITORY_FIELD)
    const choices = wrapperRef.findAll(`[data-ui="${NS}.clause.repository"]`)
    expect(choices.map(choice => choice.attributes('data-value'))).toEqual(['repo-a', 'repo-b'])
    await choices[0]!.setValue(true)
    await wrapperRef.findAll(`[data-ui="${NS}.clause.repository"]`)[1]!.setValue(true)
    const emitted = wrapperRef.emitted('update:clauses')?.at(-1)?.[0] as SavedPrViewDraftClause[]
    expect(emitted).toHaveLength(1)
    expect(emitted[0]).toMatchObject({ field: SAVED_PR_VIEW_REPOSITORY_FIELD, values: ['repo-a', 'repo-b'] })
  })

  it('keeps a selected repository that is not among the known ones', () => {
    const wrapperRef = mountBuilder([{ field: SAVED_PR_VIEW_REPOSITORY_FIELD, value: '', values: ['repo-gone'] }])
    const choices = wrapperRef.findAll(`[data-ui="${NS}.clause.repository"]`)
    expect(choices.map(choice => choice.attributes('data-value'))).toEqual(['repo-a', 'repo-b', 'repo-gone'])
    expect(choices.map(choice => (choice.element as HTMLInputElement).checked)).toEqual([false, false, true])
  })

  it('negates a clause and emits the operator change', async () => {
    const wrapperRef = mountBuilder([{ field: 'author', value: 'ada' }])
    await wrapperRef.get(`[data-ui="${NS}.clause.negated"]`).setValue(true)
    expect(wrapperRef.emitted('update:clauses')?.at(-1)?.[0]).toEqual([{ field: 'author', value: 'ada', negated: true }])
    await wrapperRef.get(`[data-ui="${NS}.operator"]`).setValue('or')
    expect(wrapperRef.emitted('update:operator')?.at(-1)).toEqual(['or'])
  })
})
