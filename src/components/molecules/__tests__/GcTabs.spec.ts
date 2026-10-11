import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcTabs from '@/components/molecules/GcTabs.vue'

const tabs = [
  { id: 'first', label: 'First', count: 3 },
  { id: 'second', label: 'Second' },
  { id: 'third', label: 'Third', disabled: true },
] as const

describe('GcTabs', () => {
  it.each(['underline', 'segmented'] as const)('renders the %s variant with counts and selection', variant => {
    const wrapper = mount(GcTabs, { props: { tabs, modelValue: 'first', label: 'Sections', variant } })
    expect(tabs.length).toBeGreaterThan(1)
    expect(wrapper.get('[role="tablist"]').attributes('aria-label')).toBe('Sections')
    expect(wrapper.get('[role="tablist"]').classes()).toContain(`gc-tabs--${variant}`)
    const controls = wrapper.findAll('[role="tab"]')
    expect(controls).toHaveLength(tabs.length)
    expect(controls.map(control => control.attributes('aria-selected'))).toEqual(['true', 'false', 'false'])
    expect(controls.map(control => control.attributes('tabindex'))).toEqual(['0', '-1', '-1'])
    expect(controls[0]?.text()).toContain('3')
    expect(controls[0]?.find('[data-count-badge]').text()).toBe('3')
  })

  it('moves focus with arrow keys, skips disabled tabs, and emits the selected id', async () => {
    const wrapper = mount(GcTabs, {
      props: { tabs, modelValue: 'first', label: 'Sections' },
      attachTo: document.body,
    })
    try {
      const controls = wrapper.findAll<HTMLElement>('[role="tab"]')
      controls[0]?.element.focus()
      await controls[0]?.trigger('keydown', { key: 'ArrowRight' })
      expect(document.activeElement).toBe(controls[1]?.element)
      expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual(['second'])
      await wrapper.setProps({ modelValue: 'second' })
      expect(controls.map(control => control.attributes('tabindex'))).toEqual(['-1', '0', '-1'])
      await controls[1]?.trigger('keydown', { key: 'ArrowRight' })
      expect(document.activeElement).toBe(controls[0]?.element)
      expect(wrapper.emitted('update:modelValue')?.at(-1)).toEqual(['first'])
    } finally {
      wrapper.unmount()
    }
  })
})
