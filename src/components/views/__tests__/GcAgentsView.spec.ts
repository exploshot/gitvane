import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcAgentsView from '@/components/views/GcAgentsView.vue'
import { SETTINGS_COPY } from '@/constants/settings'
import { RAIL_DESTINATIONS } from '@/constants/shell'

enableAutoUnmount(afterEach)

describe('GcAgentsView', () => {
  it('shows agent availability without tracker IDs and renders no dispatch control that cannot work', () => {
    const agents = RAIL_DESTINATIONS.find(destination => destination.view === 'agents')
    expect(agents).toBeDefined()
    expect(agents?.comingSoon).toBe(true)

    const wrapper = mount(GcAgentsView)

    expect(wrapper.text()).not.toMatch(/NGG-\d+/)
    expect(wrapper.text()).toContain(SETTINGS_COPY.unavailableReason)
    expect(wrapper.text()).not.toMatch(/not implemented/i)
    expect(wrapper.findAll('button')).toHaveLength(0)
  })
})
