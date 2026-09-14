import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'

import GcAgentsView from '@/components/views/GcAgentsView.vue'
import { SETTINGS_COPY } from '@/constants/settings'
import { RAIL_DESTINATIONS } from '@/constants/shell'

enableAutoUnmount(afterEach)

describe('GcAgentsView', () => {
  it('names the ticket blocking the agent runtime and renders no dispatch control that cannot work', () => {
    const agents = RAIL_DESTINATIONS.find(destination => destination.view === 'agents')
    expect(agents).toBeDefined()
    expect(agents?.blockedBy).not.toBeNull()

    const wrapper = mount(GcAgentsView)

    expect(wrapper.text()).toContain(agents!.blockedBy as string)
    expect(wrapper.text()).toContain(SETTINGS_COPY.unavailableReason)
    expect(wrapper.findAll('button')).toHaveLength(0)
  })
})
