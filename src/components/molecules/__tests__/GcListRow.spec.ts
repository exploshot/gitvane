import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcListRow from '@/components/molecules/GcListRow.vue'
import { LIST_ROW_DENSITIES, LIST_ROW_LAYOUTS } from '@/constants/shell'

describe('GcListRow', () => {
  it('renders leading, title, subtitle, meta, and actions', () => {
    const wrapper = mount(GcListRow, { slots: {
      leading: '<i data-leading />',
      title: 'Title',
      subtitle: 'Subtitle',
      meta: '<time>Yesterday</time>',
      actions: '<span data-action>Open</span>',
    } })
    expect(wrapper.find('[data-leading]').exists()).toBe(true)
    expect(wrapper.text()).toContain('Title')
    expect(wrapper.text()).toContain('Subtitle')
    expect(wrapper.get('time').text()).toBe('Yesterday')
    expect(wrapper.get('[data-action]').text()).toBe('Open')
  })

  it('wraps the full title and subtitle when requested', () => {
    const wrapper = mount(GcListRow, { props: { textWrap: 'wrap' }, slots: {
      title: 'A long pull request title that needs several lines',
      subtitle: 'A long repository path and account label that need several lines',
    } })
    const text = wrapper.get('.flex-col')
    expect(text.element.children.length).toBeGreaterThan(0)
    expect(text.element.children).toHaveLength(2)
    for (const child of text.element.children) {
      expect(child.classList.contains('whitespace-normal')).toBe(true)
      expect(child.classList.contains('break-words')).toBe(true)
      expect(child.classList.contains('overflow-hidden')).toBe(false)
      expect(child.classList.contains('truncate')).toBe(false)
    }
    expect(wrapper.text()).toContain('several lines')
  })

  it('shares selection semantics and density classes', async () => {
    const wrapper = mount(GcListRow, { props: { selected: true, density: 'compact' }, attrs: { role: 'option' }, slots: { title: 'First' } })
    expect(wrapper.attributes('aria-selected')).toBe('true')
    expect(wrapper.attributes('aria-current')).toBeUndefined()
    expect(wrapper.classes()).toContain(LIST_ROW_DENSITIES.compact.split(' ')[0])
    await wrapper.setProps({ selected: false, density: 'comfortable' })
    expect(wrapper.attributes('aria-selected')).toBe('false')
    expect(wrapper.classes()).toContain(LIST_ROW_DENSITIES.comfortable.split(' ')[0])
  })

  it('stretches stacked rows and centres inline rows', async () => {
    const wrapper = mount(GcListRow, { slots: { default: 'Row' } })
    expect(wrapper.classes()).toEqual(expect.arrayContaining(LIST_ROW_LAYOUTS.inline.split(' ')))
    await wrapper.setProps({ layout: 'stacked' })
    expect(wrapper.classes()).toEqual(expect.arrayContaining(LIST_ROW_LAYOUTS.stacked.split(' ')))
    expect(wrapper.classes()).not.toContain(LIST_ROW_LAYOUTS.inline)
  })

  it('activates a div from Enter and Space and blocks disabled activation', async () => {
    const wrapper = mount(GcListRow, { props: { as: 'div' }, slots: { title: 'Open' } })
    expect(wrapper.attributes('role')).toBe('button')
    expect(wrapper.attributes('tabindex')).toBe('0')
    await wrapper.trigger('keydown', { key: 'Enter' })
    await wrapper.trigger('keydown', { key: ' ' })
    expect(wrapper.emitted('click')).toHaveLength(2)
    await wrapper.setProps({ disabled: true })
    await wrapper.trigger('keydown', { key: 'Enter' })
    await wrapper.trigger('click')
    expect(wrapper.emitted('click')).toHaveLength(2)
    expect(wrapper.attributes('aria-disabled')).toBe('true')
    expect(wrapper.attributes('tabindex')).toBe('-1')
  })

  it('uses native button and link activation', () => {
    const button = mount(GcListRow, { slots: { title: 'Open' } })
    const link = mount(GcListRow, { props: { as: 'a' }, attrs: { href: '/history' }, slots: { title: 'History' } })
    expect(button.element.tagName).toBe('BUTTON')
    expect(button.attributes('type')).toBe('button')
    expect(link.element.tagName).toBe('A')
    expect(link.attributes('href')).toBe('/history')
  })
})
