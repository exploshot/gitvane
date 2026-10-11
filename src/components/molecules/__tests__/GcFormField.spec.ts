import { h } from 'vue'
import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'

describe('GcFormField', () => {
  it('connects a hint to the control and exposes the required marker', async () => {
    const wrapper = mount(GcFormField, {
      props: { label: 'Repository', hint: 'Use a local path', required: true },
      slots: { default: () => h(GcTextInput) },
    })
    const hint = wrapper.get('small')
    expect(hint.text()).toBe('Use a local path')
    expect(wrapper.get('input').attributes('aria-describedby')).toBe(hint.attributes('id'))
    expect(wrapper.get('label').text()).toContain('Repository *')
    await wrapper.setProps({ hint: undefined })
    expect(wrapper.find('small').exists()).toBe(false)
    expect(wrapper.get('input').attributes('aria-describedby')).toBeUndefined()
  })
})
