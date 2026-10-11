import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcIsland from '@/components/atoms/GcIsland.vue'

const TAGS = ['div', 'header', 'section', 'aside'] as const

describe('GcIsland', () => {
  it('defaults to a div and renders slot content with the island surface class', () => {
    const wrapper = mount(GcIsland, { slots: { default: '<span data-child>content</span>' } })
    expect(wrapper.element.tagName).toBe('DIV')
    expect(wrapper.classes()).toContain('gc-island')
    expect(wrapper.find('[data-child]').text()).toBe('content')
    expect(wrapper.vm.getElement()).toBe(wrapper.element)
  })

  it('renders every supported landmark tag via the as prop', () => {
    expect(TAGS.length).toBeGreaterThan(0)
    for (const tag of TAGS) {
      const wrapper = mount(GcIsland, { props: { as: tag } })
      expect(wrapper.element.tagName).toBe(tag.toUpperCase())
      expect(wrapper.classes()).toContain('gc-island')
    }
  })

  it('merges a fallthrough class and forwards arbitrary attributes onto the root element', () => {
    const wrapper = mount(GcIsland, {
      props: { as: 'section' },
      attrs: { class: 'review-diff', 'data-ui': 'workspace.toolbar', 'aria-label': 'Diff' },
    })
    expect(wrapper.classes()).toEqual(expect.arrayContaining(['gc-island', 'review-diff']))
    expect(wrapper.attributes('data-ui')).toBe('workspace.toolbar')
    expect(wrapper.attributes('aria-label')).toBe('Diff')
  })
})
