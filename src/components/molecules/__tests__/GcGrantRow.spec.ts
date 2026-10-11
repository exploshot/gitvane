import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcGrantRow from '@/components/molecules/GcGrantRow.vue'

describe('GcGrantRow', () => {
  it('keeps grant details and trailing actions in the same list row', () => {
    const wrapper = mount(GcGrantRow, {
      props: { ui: 'repo.grants.row' },
      slots: { default: '<p data-detail>Repository</p>', trailing: '<button data-revoke>Revoke</button>' },
    })
    expect(wrapper.element.tagName).toBe('LI')
    expect(wrapper.attributes('data-ui')).toBe('repo.grants.row')
    expect(wrapper.get('[data-detail]').element.parentElement?.classList.contains('flex-1')).toBe(true)
    expect(wrapper.get('[data-revoke]').element.parentElement).toBe(wrapper.element)
  })
})
