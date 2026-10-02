import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcAgentsView from '@/components/views/GcAgentsView.vue'
import { SETTINGS_COPY } from '@/constants/settings'
import { RAIL_DESTINATIONS } from '@/constants/shell'

const SHIPPED_RAIL_VIEWS = ['home', 'repository', 'pullRequests'] as const

enableAutoUnmount(afterEach)

describe('GcAgentsView', () => {
  it('keeps the unavailable agent view out of primary navigation and renders no dispatch control', () => {
    expect(RAIL_DESTINATIONS.map(({ view }) => view)).toEqual(SHIPPED_RAIL_VIEWS)

    const wrapper = mount(GcAgentsView)

    expect(wrapper.text()).not.toMatch(/NGG-\d+/)
    expect(wrapper.text()).toContain(SETTINGS_COPY.unavailableReason)
    expect(wrapper.text()).not.toMatch(/not implemented/i)
    expect(wrapper.findAll('button')).toHaveLength(0)
  })
})
