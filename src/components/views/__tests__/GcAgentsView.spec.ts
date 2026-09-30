import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcAgentsView from '@/components/views/GcAgentsView.vue'
import { SETTINGS_COPY } from '@/constants/settings'
import { RAIL_DESTINATIONS } from '@/constants/shell'

enableAutoUnmount(afterEach)

describe('GcAgentsView', () => {
  it('keeps the unavailable agent view out of primary navigation and renders no dispatch control', () => {
    expect(RAIL_DESTINATIONS.length).toBeGreaterThan(0)
    expect(RAIL_DESTINATIONS.some(destination => destination.view === 'agents')).toBe(false)

    const wrapper = mount(GcAgentsView)

    expect(wrapper.text()).not.toMatch(/NGG-\d+/)
    expect(wrapper.text()).toContain(SETTINGS_COPY.unavailableReason)
    expect(wrapper.text()).not.toMatch(/not implemented/i)
    expect(wrapper.findAll('button')).toHaveLength(0)
  })
})
