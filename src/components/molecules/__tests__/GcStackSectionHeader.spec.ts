import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStackSectionHeader from '@/components/molecules/GcStackSectionHeader.vue'

describe('GcStackSectionHeader', () => {
  it('uses the shared label treatment with a muted count', () => {
    const wrapper = mount(GcStackSectionHeader, { props: { label: 'Stacks', count: 0 } })
    expect(wrapper.getComponent(GcSectionLabel).props('label')).toBe('Stacks')
    expect(wrapper.get('.stack-section-count').text()).toBe('0')
  })

  it('places a trailing control without an empty count', () => {
    const wrapper = mount(GcStackSectionHeader, {
      props: { label: 'Stack overview' },
      slots: { default: '<button>main</button>' },
    })
    expect(wrapper.find('.stack-section-count').exists()).toBe(false)
    expect(wrapper.get('.stack-section-action button').text()).toBe('main')
  })
})
