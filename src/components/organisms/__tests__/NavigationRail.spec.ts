import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcPresenceDot from '@/components/atoms/GcPresenceDot.vue'
import RailItem from '@/components/molecules/RailItem.vue'
import NavigationRail from '@/components/organisms/NavigationRail.vue'
import { SHELL_COPY } from '@/constants/copy'
import { RAIL_DESTINATIONS } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

enableAutoUnmount(afterEach)

describe('NavigationRail', () => {
  it('keeps repository navigation live without fabricated badges or presence', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    const shell = useShellStore(pinia)
    const wrapper = mount(NavigationRail, { global: { plugins: [pinia] } })
    const destinations = wrapper.findAllComponents(RailItem)

    expect(destinations.length).toBeGreaterThan(0)
    expect(destinations).toHaveLength(RAIL_DESTINATIONS.length)
    for (const destination of destinations) {
      expect(destination.get('button').element.disabled).toBe(destination.props('label') !== SHELL_COPY.home)
      expect(destination.props('present')).toBe(false)
      expect(destination.vm.$slots.badge).toBeUndefined()
    }
    expect(wrapper.findComponent(GcPresenceDot).exists()).toBe(false)

    repository.repoPath = '/repository'
    await nextTick()
    for (const destination of destinations) {
      expect(destination.get('button').element.disabled).toBe(false)
      await destination.get('button').trigger('click')
      expect(destination.attributes('aria-current')).toBe('page')
      expect(SHELL_COPY[shell.activeView]).toBe(destination.props('label'))
    }
    expect(wrapper.findComponent(GcPresenceDot).exists()).toBe(false)
  })
})
