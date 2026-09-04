import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import RailItem from '@/components/molecules/RailItem.vue'
import NavigationRail from '@/components/organisms/NavigationRail.vue'
import { SHELL_COPY } from '@/constants/copy'
import { RAIL_DESTINATIONS } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

enableAutoUnmount(afterEach)

describe('NavigationRail', () => {
  it('renders configured destinations and marks the active page', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const wrapper = mount(NavigationRail, { global: { plugins: [pinia] } })
    const destinations = wrapper.findAllComponents(RailItem)

    expect(destinations.length).toBeGreaterThan(0)
    expect(destinations).toHaveLength(RAIL_DESTINATIONS.length)
    expect(wrapper.findAll('[aria-current="page"]')).toHaveLength(1)
    for (const destination of destinations) {
      expect(destination.get('button').element.disabled).toBe(destination.props('label') !== SHELL_COPY.home)
      expect(destination.attributes('aria-current')).toBe(
        destination.props('label') === SHELL_COPY[shell.activeView] ? 'page' : undefined,
      )
    }

    repository.repoPath = '/repository'
    await nextTick()
    for (const destination of destinations) {
      expect(destination.get('button').element.disabled).toBe(false)
      await destination.get('button').trigger('click')
      expect(destination.attributes('aria-current')).toBe('page')
      expect(wrapper.findAll('[aria-current="page"]')).toHaveLength(1)
      expect(SHELL_COPY[shell.activeView]).toBe(destination.props('label'))
    }
  })
})
