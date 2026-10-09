import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcDashboardTemplate from '@/components/templates/GcDashboardTemplate.vue'

enableAutoUnmount(afterEach)

describe('GcDashboardTemplate', () => {
  it('wraps dashboard cards to the available grid width and keeps the next row scrollable', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/components/templates/GcDashboardTemplate.vue'), 'utf8')
    expect(source).toContain('repeat(auto-fit, minmax(min(100%, var(--gc-dashboard-column-min-width)), 1fr))')
    expect(source).toContain('--gc-dashboard-column-min-width: var(--gc-size-392)')
    expect(source).not.toMatch(/\.dashboard-content\s*\{[^}]*overflow:\s*hidden/)
  })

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
