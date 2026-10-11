import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { STATUS_PILL_SIZES, STATUS_TONES } from '@/constants/shell'
import type { StatusTone } from '@/constants/shell'

const TONES: StatusTone[] = ['neutral', 'accent', 'success', 'warning', 'danger', 'info']

describe('GcStatusPill', () => {
  it.each(TONES)('renders the %s tone', tone => {
    const wrapper = mount(GcStatusPill, { props: { tone, label: 'State' } })
    expect(wrapper.text()).toBe('State')
    for (const token of STATUS_TONES[tone].split(' ')) expect(wrapper.classes()).toContain(token)
  })

  it.each(['sm', 'md'] as const)('renders the %s size with the shared radius', size => {
    const wrapper = mount(GcStatusPill, { props: { tone: 'neutral', label: 'State', size } })
    expect(wrapper.classes()).toContain('rounded-gc-20')
    for (const token of STATUS_PILL_SIZES[size].split(' ')) expect(wrapper.classes()).toContain(token)
  })

  it('renders an optional icon or dot before the label', () => {
    const icon = mount(GcStatusPill, { props: { tone: 'info', label: 'Remote', icon: 'remote' } })
    expect(icon.getComponent(GcIcon).props('name')).toBe('remote')
    expect(icon.get('svg').attributes('aria-hidden')).toBe('true')
    const dot = mount(GcStatusPill, { props: { tone: 'success', label: 'Healthy', dot: true } })
    expect(dot.get('[aria-hidden="true"]').classes()).toContain('bg-current')
    expect(dot.text()).toBe('Healthy')
  })

  it('renders an agent count with its accessible label', () => {
    const wrapper = mount(GcStatusPill, {
      props: { tone: 'neutral', label: '3', icon: 'agents' },
      attrs: { 'aria-label': '3 agents' },
    })
    expect(wrapper.getComponent(GcIcon).props('name')).toBe('agents')
    expect(wrapper.attributes('aria-label')).toBe('3 agents')
    expect(wrapper.text()).toBe('3')
  })
})
