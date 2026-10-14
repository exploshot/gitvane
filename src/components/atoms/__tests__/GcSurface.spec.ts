import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcSurface from '@/components/atoms/GcSurface.vue'

const TONES = ['raised', 'sunken'] as const
const PADDINGS = ['none', 'sm', 'md'] as const

describe('GcSurface', () => {
  it('renders a raised div without padding by default', () => {
    const wrapper = mount(GcSurface, { slots: { default: '<span data-child>content</span>' } })
    expect(wrapper.element.tagName).toBe('DIV')
    expect(wrapper.classes()).toEqual(expect.arrayContaining(['gc-surface', 'gc-surface--raised', 'gc-surface--padding-none']))
    expect(wrapper.find('[data-child]').text()).toBe('content')
  })

  it('renders every tone and padding with a semantic tag', () => {
    expect(TONES.length * PADDINGS.length).toBeGreaterThan(0)
    for (const tone of TONES) for (const padding of PADDINGS) {
      const wrapper = mount(GcSurface, { props: { as: 'section', tone, padding } })
      expect(wrapper.element.tagName).toBe('SECTION')
      expect(wrapper.classes()).toEqual(expect.arrayContaining([`gc-surface--${tone}`, `gc-surface--padding-${padding}`]))
    }
  })

  it('renders the island variant and exposes its element', () => {
    const wrapper = mount(GcSurface, { props: { as: 'aside', variant: 'island' } })
    expect(wrapper.element.tagName).toBe('ASIDE')
    expect(wrapper.classes()).toContain('gc-surface--island')
    expect(wrapper.vm.getElement()).toBe(wrapper.element)
  })

  it('forwards attributes and merges classes', () => {
    const wrapper = mount(GcSurface, { attrs: { class: 'custom', 'data-ui': 'surface', role: 'status' } })
    expect(wrapper.classes()).toContain('custom')
    expect(wrapper.attributes('data-ui')).toBe('surface')
    expect(wrapper.attributes('role')).toBe('status')
  })
})
