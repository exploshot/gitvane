import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcDashboardTemplate from '@/components/templates/GcDashboardTemplate.vue'

enableAutoUnmount(afterEach)

describe('GcDashboardTemplate', () => {
  it('omits the aside when neither attention nor connections are provided', () => {
    const wrapper = mount(GcDashboardTemplate)
    expect(wrapper.find('.dashboard-aside').exists()).toBe(false)
  })

  it('renders header, repositories and an aside for attention', () => {
    const wrapper = mount(GcDashboardTemplate, {
      slots: { header: '<h1>Workspace</h1>', repositories: '<span>Repositories</span>', attention: '<span>Attention</span>' },
    })
    expect(wrapper.get('header h1').text()).toBe('Workspace')
    expect(wrapper.get('.dashboard-repositories').text()).toBe('Repositories')
    expect(wrapper.get('.dashboard-aside').text()).toBe('Attention')
  })
})
