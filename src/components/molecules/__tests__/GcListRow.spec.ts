import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import { parse } from 'vue/compiler-sfc'

import GcListRow from '@/components/molecules/GcListRow.vue'
import { LIST_ROW_DENSITIES, LIST_ROW_LAYOUTS } from '@/constants/shell'

const consumerSources = import.meta.glob<string>('/src/components/**/*.vue', {
  query: '?raw', import: 'default', eager: true,
})
const EXPECTED_CONSUMER_FILES = 30
const EXPECTED_ROW_INSTANCES = 37

function listRowBindings(node: unknown): boolean[] {
  if (typeof node !== 'object' || node === null) return []
  const element = node as {
    tag?: string
    props?: { name: string; arg?: { content?: string } }[]
    children?: unknown[]
  }
  const own = element.tag === 'GcListRow'
    ? [element.props?.some(prop => prop.name === 'bind' && prop.arg?.content === 'full-title') === true]
    : []
  return [...own, ...(element.children ?? []).flatMap(listRowBindings)]
}

describe('GcListRow', () => {
  it('keeps title text on one truncated line without losing the native title', () => {
    const title = 'pki-16-spec-and-combination-tests-with-additional-coverage-for-branch-discovery'
    const fullTitle = `refs/heads/${title}`
    const wrapper = mount(GcListRow, { props: { fullTitle }, slots: { title } })
    const titles = wrapper.findAll('span.truncate')
    expect(titles.length).toBeGreaterThan(0)
    expect(wrapper.get('span.truncate').classes()).toEqual(expect.arrayContaining(['min-w-0', 'truncate']))
    expect(wrapper.get('span.truncate').text()).toBe(title)
    expect(wrapper.attributes('title')).toBe(fullTitle)
  })

  it('requires a full title binding in every consumer', () => {
    const consumers = Object.entries(consumerSources).flatMap(([path, source]) => {
      const template = parse(source, { filename: path }).descriptor.template
      if (template === null) return []
      const bindings = listRowBindings(template.ast)
      return bindings.length === 0 ? [] : [{ path, bindings }]
    })
    const bindings = consumers.flatMap(consumer => consumer.bindings)
    expect(consumers.length).toBeGreaterThan(0)
    expect(bindings.length).toBeGreaterThan(0)
    expect(consumers).toHaveLength(EXPECTED_CONSUMER_FILES)
    expect(bindings).toHaveLength(EXPECTED_ROW_INSTANCES)
    expect(consumers.filter(consumer => consumer.bindings.includes(false)).map(consumer => consumer.path)).toEqual([])
  })

  it('renders leading, title, subtitle, meta, and actions', () => {
    const wrapper = mount(GcListRow, { props: { fullTitle: 'Title' }, slots: {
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
    const wrapper = mount(GcListRow, { props: { fullTitle: 'A long pull request title', textWrap: 'wrap' }, slots: {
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
    const wrapper = mount(GcListRow, { props: { fullTitle: 'First', selected: true, density: 'compact' }, attrs: { role: 'option' }, slots: { title: 'First' } })
    expect(wrapper.attributes('aria-selected')).toBe('true')
    expect(wrapper.attributes('aria-current')).toBeUndefined()
    expect(wrapper.classes()).toContain(LIST_ROW_DENSITIES.compact.split(' ')[0])
    await wrapper.setProps({ selected: false, density: 'comfortable' })
    expect(wrapper.attributes('aria-selected')).toBe('false')
    expect(wrapper.classes()).toContain(LIST_ROW_DENSITIES.comfortable.split(' ')[0])
  })

  it('stretches stacked rows and centres inline rows', async () => {
    const wrapper = mount(GcListRow, { props: { fullTitle: 'Row' }, slots: { default: 'Row' } })
    expect(wrapper.attributes('title')).toBe('Row')
    expect(wrapper.classes()).toEqual(expect.arrayContaining(LIST_ROW_LAYOUTS.inline.split(' ')))
    await wrapper.setProps({ layout: 'stacked' })
    expect(wrapper.classes()).toEqual(expect.arrayContaining(LIST_ROW_LAYOUTS.stacked.split(' ')))
    expect(wrapper.classes()).not.toContain(LIST_ROW_LAYOUTS.inline)
  })

  it('activates a div from Enter and Space and blocks disabled activation', async () => {
    const wrapper = mount(GcListRow, { props: { fullTitle: 'Open', as: 'div' }, slots: { title: 'Open' } })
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
    const button = mount(GcListRow, { props: { fullTitle: 'Open' }, slots: { title: 'Open' } })
    const link = mount(GcListRow, { props: { fullTitle: 'History', as: 'a' }, attrs: { href: '/history' }, slots: { title: 'History' } })
    expect(button.element.tagName).toBe('BUTTON')
    expect(button.attributes('type')).toBe('button')
    expect(link.element.tagName).toBe('A')
    expect(link.attributes('href')).toBe('/history')
  })
  it('lets the meta slot shrink only when the row opts in', () => {
    const slots = { title: 'origin', meta: 'Provider unknown' }
    const fixed = mount(GcListRow, { props: { fullTitle: 'origin' }, slots })
    const shrinking = mount(GcListRow, { props: { fullTitle: 'origin', metaShrink: true }, slots })
    expect(fixed.get('span.max-w-full').classes()).toContain('shrink-0')
    expect(shrinking.get('span.max-w-full').classes()).toContain('shrink')
    expect(shrinking.get('span.max-w-full').classes()).not.toContain('shrink-0')
  })
})
