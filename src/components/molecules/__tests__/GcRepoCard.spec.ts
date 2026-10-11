import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcRepoCard from '@/components/molecules/GcRepoCard.vue'

const LONG_NAME = 'this-is-an-extremely-long-repository-folder-name-that-should-not-wrap-across-multiple-lines'

describe('GcRepoCard', () => {
  it('truncates a long repository name onto a single line instead of wrapping it', () => {
    const wrapper = mount(GcRepoCard, {
      props: { path: '/qa/' + LONG_NAME, name: LONG_NAME, openedAt: 'Sep 26', openedAtIso: new Date(0).toISOString() },
    })
    const nameSpan = wrapper.findAll('span').find((span) => span.text() === LONG_NAME && span.classes().includes('truncate'))
    expect(nameSpan).toBeDefined()
    expect(nameSpan?.classes()).toEqual(expect.arrayContaining(['truncate', 'min-w-0']))
    const row = nameSpan?.element.parentElement
    expect(row?.className).not.toContain('flex-wrap')
  })

  it('keeps the active badge from being squeezed by the truncating name', () => {
    const wrapper = mount(GcRepoCard, {
      props: { path: '/qa/' + LONG_NAME, name: LONG_NAME, openedAt: 'Sep 26', openedAtIso: new Date(0).toISOString(), active: true },
    })
    const badge = wrapper.findAll('span').find((span) => span.text() === 'Current')
    expect(badge?.classes()).toContain('shrink-0')
    expect(wrapper.get('.repo-row').attributes('aria-current')).toBe('true')
  })

  it('orders freshness, open and overflow in one trailing group', () => {
    const wrapper = mount(GcRepoCard, {
      props: { path: '/qa/repository', name: 'repository', openedAt: 'Sep 26', openedAtIso: new Date(0).toISOString(), removable: true },
    })
    const actions = wrapper.get('.repo-actions')
    expect(Array.from(actions.element.children).map(child => child.classList.contains('repo-freshness')
      ? 'freshness' : child.classList.contains('repo-open') ? 'open' : 'overflow'))
      .toEqual(['freshness', 'open', 'overflow'])
  })
})
