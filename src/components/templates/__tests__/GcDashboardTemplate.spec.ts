import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcDashboardTemplate from '@/components/templates/GcDashboardTemplate.vue'

enableAutoUnmount(afterEach)

describe('GcDashboardTemplate', () => {
  it('omits the toolbar when no toolbar slot content is provided', () => {
    const wrapper = mount(GcDashboardTemplate)
    expect(wrapper.find('[data-ui="workspace.toolbar"]').exists()).toBe(false)
  })

  it('renders the toolbar when toolbar slot content is provided', () => {
    const wrapper = mount(GcDashboardTemplate, {
      slots: { toolbar: '<span>active</span>' },
    })
    expect(wrapper.find('[data-ui="workspace.toolbar"]').exists()).toBe(true)
    expect(wrapper.text()).toContain('active')
  })
})
