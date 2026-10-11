import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { nextTick } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcCommitGraphRow from '@/components/organisms/GcCommitGraphRow.vue'
import { childCommit, FIXTURE_NOW_MS, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { GRAPH_REF_MENU_GEOMETRY, GRAPH_REF_MENU_OVERSCAN_ROWS } from '@/constants/graphRefMenu'
import { GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'

enableAutoUnmount(afterEach)
const current = { ...makeBranch('current', childCommit.sha), isHead: true }
const occupied = makeBranch('occupied', childCommit.sha)
const available = makeBranch('available', childCommit.sha)
const triggerSelector = '[data-ref-menu-trigger]'
const menuSelector = '[data-graph-ref-menu]'
const rowSelector = '[data-graph-ref-item]'
function panel(refs = [current, occupied, available]) {
  return mount(GcCommitGraphRow, {
    attachTo: document.body,
    props: { commit: childCommit, refs, selected: false, now: FIXTURE_NOW_MS, repositoryKey: '/repo', contextKey: 'scope',
      worktreeBranches: [{ path: '/repo', branchName: 'current' }, { path: '/linked', branchName: 'occupied' }] },
  })
}
const menu = () => document.querySelector<HTMLElement>(menuSelector)
beforeEach(() => { setActivePinia(createPinia()); vi.useFakeTimers() })
afterEach(() => { vi.useRealTimers() })

describe('graph ref menu interaction', () => {
  it('expands a collapsed ref stack on hover without changing the commit row height', async () => {
    const refs = [current, occupied, available]
    expect(refs.length).toBeGreaterThan(1)
    const wrapper = panel(refs)
    const height = (wrapper.element as HTMLElement).style.height
    const trigger = wrapper.get(triggerSelector)
    expect(wrapper.findAll('[data-ref-column] button').length).toBe(1)
    expect(wrapper.get('[data-ref-column]').text()).toContain(GRAPH_WORKSPACE_COPY.additionalRefs(refs.length - 1))
    expect(menu()).toBeNull()

    await trigger.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.openDelayMs)

    const expanded = [...document.querySelectorAll<HTMLElement>('[data-ref-full-name]')]
    expect(expanded.length).toBe(refs.length)
    expect(expanded.map(entry => entry.textContent)).toEqual(refs.map(ref => ref.fullName))
    expect((wrapper.element as HTMLElement).style.height).toBe(height)
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('keeps zero refs empty, a single ref accessible and all real multiple refs discoverable', async () => {
    const empty = panel([])
    expect(empty.find(triggerSelector).exists()).toBe(false)
    const wrapper = panel([available])
    await wrapper.get(triggerSelector).trigger('click')
    expect(document.querySelectorAll(rowSelector)).toHaveLength(1)
    expect(menu()?.textContent).toContain(available.fullName)
    await wrapper.setProps({ refs: [current, occupied, available] })
    expect(menu()).toBeNull()
    await wrapper.get(triggerSelector).trigger('click')
    expect(document.querySelectorAll(rowSelector)).toHaveLength(3)
    expect([...document.querySelectorAll('[data-ref-full-name]')].map(e => e.textContent)).toEqual([current.fullName, occupied.fullName, available.fullName])
    expect(document.querySelectorAll('[data-ref-current]')).toHaveLength(1)
    expect(document.querySelectorAll('[data-ref-worktree]')).toHaveLength(2)
    expect(wrapper.emitted('select')).toBeUndefined()
    expect(wrapper.emitted('switchRef')).toBeUndefined()
  })

  it('cancels early hover and keeps the pointer gap open when entering the menu', async () => {
    const wrapper = panel()
    const trigger = wrapper.get(triggerSelector)
    await trigger.trigger('mouseenter')
    await trigger.trigger('mouseleave')
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.openDelayMs)
    expect(menu()).toBeNull()
    await trigger.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.openDelayMs)
    expect(menu()).not.toBeNull()
    await trigger.trigger('mouseleave')
    menu()?.dispatchEvent(new MouseEvent('mouseenter'))
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.closeDelayMs)
    expect(menu()).not.toBeNull()
    menu()?.dispatchEvent(new MouseEvent('mouseleave'))
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.closeDelayMs)
    expect(menu()).toBeNull()
  })

  it('keeps a hover-open menu visible while its action has keyboard focus', async () => {
    const wrapper = panel()
    await wrapper.get(triggerSelector).trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.openDelayMs)
    const action = menu()?.querySelector<HTMLButtonElement>('button')
    expect(action).toBeDefined()
    action?.focus()
    menu()?.dispatchEvent(new MouseEvent('mouseleave'))
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.closeDelayMs)
    expect(menu()).not.toBeNull()
    expect(document.activeElement).toBe(action)
    expect(wrapper.emitted('switchRef')).toBeUndefined()
    expect(wrapper.emitted('openRefWorktree')).toBeUndefined()
  })

  it('opens on focus and pins on click, then Escape returns focus without reopening', async () => {
    const wrapper = panel()
    const trigger = wrapper.get<HTMLButtonElement>(triggerSelector)
    trigger.element.focus()
    await nextTick()
    expect(menu()).not.toBeNull()
    await trigger.trigger('click')
    await trigger.trigger('mouseleave')
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.closeDelayMs)
    expect(menu()).not.toBeNull()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await nextTick()
    expect(menu()).toBeNull()
    expect(document.activeElement).toBe(trigger.element)
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.openDelayMs)
    expect(menu()).toBeNull()
  })

  it('dismisses outside and preserves non-chip row selection with no nested buttons', async () => {
    const wrapper = panel()
    expect(wrapper.find('button button').exists()).toBe(false)
    await wrapper.get(triggerSelector).trigger('click')
    document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
    await nextTick()
    expect(menu()).toBeNull()
    await wrapper.get('[data-ref-column]').trigger('click')
    expect(wrapper.emitted('select')).toEqual([[childCommit.sha]])
    await wrapper.get('[data-commit-row-select]').trigger('click')
    expect(wrapper.emitted('select')).toEqual([[childCommit.sha], [childCommit.sha]])
  })

  it('emits only the explicitly clicked exact ref action with its originating scope', async () => {
    const wrapper = panel()
    await wrapper.get(triggerSelector).trigger('click')
    const rows = [...document.querySelectorAll<HTMLElement>(rowSelector)]
    expect(rows).toHaveLength(3)
    rows[1].querySelector<HTMLButtonElement>('button')?.click()
    expect(wrapper.emitted('openRefWorktree')).toEqual([[{ repositoryKey: '/repo', contextKey: 'scope', sha: childCommit.sha, fullName: occupied.fullName, worktreePath: '/linked' }]])
    rows[2].querySelector<HTMLButtonElement>('button')?.click()
    expect(wrapper.emitted('switchRef')).toEqual([[{ repositoryKey: '/repo', contextKey: 'scope', sha: childCommit.sha, fullName: available.fullName, worktreePath: null }]])
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('closes on recycled scope/ref identity and unmounts a pending hover safely', async () => {
    const wrapper = panel()
    await wrapper.get(triggerSelector).trigger('click')
    await wrapper.setProps({ contextKey: 'new-generation' })
    expect(menu()).toBeNull()
    await wrapper.get(triggerSelector).trigger('click')
    await wrapper.setProps({ commit: rootCommit, refs: [makeBranch('other', rootCommit.sha)] })
    expect(menu()).toBeNull()
    await wrapper.get(triggerSelector).trigger('mouseenter')
    wrapper.unmount()
    await vi.advanceTimersByTimeAsync(GRAPH_REF_MENU_GEOMETRY.openDelayMs)
    expect(menu()).toBeNull()
  })

  it('mounts a bounded slice of a large ref population and keyboard End reaches the last ref', async () => {
    const refs = Array.from({ length: 2000 }, (_, index) => makeBranch('branch-' + index, childCommit.sha))
    expect(refs).toHaveLength(2000)
    const wrapper = panel(refs)
    await wrapper.get(triggerSelector).trigger('keydown', { key: 'ArrowDown' })
    await nextTick()
    expect(document.querySelectorAll(rowSelector).length).toBeGreaterThan(0)
    expect(document.querySelectorAll(rowSelector).length).toBeLessThanOrEqual(1 + GRAPH_REF_MENU_OVERSCAN_ROWS * 2)
    menu()?.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }))
    await nextTick()
    await nextTick()
    expect(document.activeElement?.getAttribute('data-graph-ref-item')).toBe(refs[1999].fullName)
  })

  it('keeps equivalent metadata refreshes open and closes when another row owns the menu', async () => {
    const wrapper = panel()
    await wrapper.setProps({ refs: [current, occupied, available] })
    await wrapper.get(triggerSelector).trigger('click')
    await wrapper.setProps({ refs: [{ ...current }, { ...occupied }, { ...available }] })
    expect(menu()).not.toBeNull()
    await wrapper.setProps({ activeRefSha: rootCommit.sha })
    expect(menu()).toBeNull()
  })
})
