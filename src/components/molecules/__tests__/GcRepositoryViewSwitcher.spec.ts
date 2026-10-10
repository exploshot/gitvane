import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcRepositoryViewSwitcher from '@/components/molecules/GcRepositoryViewSwitcher.vue'
import { COMPARE_VIEW_TAB, CONFLICTS_VIEW_TAB, REPOSITORY_HEADER_COPY, REPOSITORY_VIEW_TABS } from '@/constants/repositoryHeader'
import type { RepositorySurface } from '@/constants/repositoryView'

enableAutoUnmount(afterEach)

function mountSwitcher(props: { surface: RepositorySurface; conflicts?: boolean; conflictCount?: number | null; compare?: boolean }) {
  return mount(GcRepositoryViewSwitcher, { props, attachTo: document.body })
}

describe('repository view switcher', () => {
  it('renders insights and branch health among the repository views with one selected, tabbable tab', () => {
    const wrapper = mountSwitcher({ surface: 'stacks' })
    const tabs = wrapper.findAll('[role="tab"]')
    expect(REPOSITORY_VIEW_TABS).toHaveLength(6)
    expect(tabs).toHaveLength(REPOSITORY_VIEW_TABS.length)
    expect(wrapper.get('[role="tablist"]').attributes('aria-label')).toBe(REPOSITORY_HEADER_COPY.views)
    expect(tabs.map(tab => tab.text())).toEqual(['History', 'Insights', 'PRs', 'Stacks', 'Branches', 'Issues'])
    expect(tabs.map(tab => tab.attributes('aria-selected'))).toEqual(['false', 'false', 'false', 'true', 'false', 'false'])
    expect(tabs.map(tab => tab.attributes('tabindex'))).toEqual(['-1', '-1', '-1', '0', '-1', '-1'])
    expect(tabs.map(tab => tab.attributes('data-repository-surface'))).toEqual(REPOSITORY_VIEW_TABS.map(tab => tab.id))
  })

  it('shows one icon per tab and none are shared', () => {
    const wrapper = mountSwitcher({ surface: 'graph', conflicts: true, compare: true })
    const tabs = wrapper.findAll('[role="tab"]')
    expect(tabs).toHaveLength(REPOSITORY_VIEW_TABS.length + 2)
    const icons = tabs.map(tab => tab.findAll('[data-ui="repo.view-switcher.icon"]'))
    for (const found of icons) expect(found).toHaveLength(1)
    const classes = icons.map(found => found[0]!.attributes('class'))
    expect(new Set(classes).size).toBe(classes.length)
  })

  it('moves focus only with arrow, Home and End keys and activates on click', async () => {
    const wrapper = mountSwitcher({ surface: 'graph' })
    const tabs = wrapper.findAll<HTMLButtonElement>('[role="tab"]')
    expect(tabs.length).toBeGreaterThan(2)
    await tabs[0]!.trigger('keydown', { key: 'ArrowRight' })
    expect(document.activeElement).toBe(tabs[1]!.element)
    await tabs[1]!.trigger('keydown', { key: 'End' })
    expect(document.activeElement).toBe(tabs[tabs.length - 1]!.element)
    await tabs[tabs.length - 1]!.trigger('keydown', { key: 'ArrowRight' })
    expect(document.activeElement).toBe(tabs[0]!.element)
    await tabs[0]!.trigger('keydown', { key: 'ArrowLeft' })
    expect(document.activeElement).toBe(tabs[tabs.length - 1]!.element)
    expect(wrapper.emitted('select')).toBeUndefined()
    expect(tabs.map(tab => tab.attributes('aria-selected'))).toEqual(['true', 'false', 'false', 'false', 'false', 'false'])
    await tabs[tabs.length - 1]!.trigger('keydown', { key: 'Enter' })
    expect(wrapper.emitted('select')).toEqual([['issues']])
    await tabs[1]!.trigger('click')
    expect(wrapper.emitted('select')).toEqual([['issues'], ['insights']])
  })

  it('keeps selection when arrowing onto the temporary conflicts segment', async () => {
    const wrapper = mountSwitcher({ surface: 'graph', conflicts: true, conflictCount: 2 })
    const tabs = wrapper.findAll<HTMLButtonElement>('[role="tab"]')
    expect(tabs).toHaveLength(REPOSITORY_VIEW_TABS.length + 1)
    await tabs[0]!.trigger('keydown', { key: 'End' })
    expect(document.activeElement).toBe(wrapper.get(`[data-repository-surface="${CONFLICTS_VIEW_TAB.id}"]`).element)
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('adds the temporary conflicts segment with its count only when asked', async () => {
    const wrapper = mountSwitcher({ surface: 'graph' })
    expect(wrapper.find(`[data-repository-surface="${CONFLICTS_VIEW_TAB.id}"]`).exists()).toBe(false)
    await wrapper.setProps({ conflicts: true, conflictCount: 3 })
    const conflicts = wrapper.get(`[data-repository-surface="${CONFLICTS_VIEW_TAB.id}"]`)
    expect(conflicts.text()).toContain(CONFLICTS_VIEW_TAB.label)
    expect(conflicts.get('[data-ui="repo.view-switcher.count"]').text()).toBe('3')
    await wrapper.setProps({ conflictCount: null })
    expect(wrapper.find('[data-ui="repo.view-switcher.count"]').exists()).toBe(false)
    await conflicts.trigger('click')
    expect(wrapper.emitted('select')?.at(-1)).toEqual([CONFLICTS_VIEW_TAB.id])
  })

  it('selects the compare segment while the compare surface is open and falls back to History focus otherwise', async () => {
    const wrapper = mountSwitcher({ surface: 'compare', compare: true })
    expect(wrapper.get(`[data-repository-surface="${COMPARE_VIEW_TAB.id}"]`).attributes('aria-selected')).toBe('true')
    await wrapper.setProps({ surface: 'rebase', compare: false })
    const selected = wrapper.findAll('[role="tab"]').filter(tab => tab.attributes('aria-selected') === 'true')
    expect(selected).toHaveLength(0)
    expect(wrapper.get('[data-repository-surface="graph"]').attributes('tabindex')).toBe('0')
  })
})
