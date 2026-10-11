import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'

describe('GcCountBadge', () => {
  it('renders zero with the muted count treatment', () => {
    const wrapper = mount(GcCountBadge, { props: { count: 0 } })
    expect(wrapper.get('[data-count-badge]').text()).toBe('0')
    expect(wrapper.classes()).toContain('bg-elev')
  })

  it('supports the accent treatment', () => {
    const wrapper = mount(GcCountBadge, { props: { count: '3', tone: 'accent' } })
    expect(wrapper.classes()).toContain('bg-acbg')
  })
})
