import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import AheadBehind from '@/components/molecules/AheadBehind.vue'
import BranchChip from '@/components/molecules/BranchChip.vue'
import StatusBar from '@/components/organisms/StatusBar.vue'
import { SHELL_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'

enableAutoUnmount(afterEach)

describe('StatusBar', () => {
  it('renders repository state and encoding without an agent counter', async () => {
    const pinia = createPinia()
    const repository = useRepositoryStore(pinia)
    const wrapper = mount(StatusBar, { global: { plugins: [pinia] } })

    expect(wrapper.get('.truncate').text()).toBe(SHELL_COPY.noRepository)
    expect(wrapper.get('footer').element.children).toHaveLength(2)
    expect(wrapper.get('.ml-auto').text()).toBe(SHELL_COPY.encoding)

    repository.$patch({
      loadState: 'ready',
      status: { head: 'main', headSha: null, detached: false, entries: [] },
    })
    await nextTick()

    expect(wrapper.getComponent(BranchChip).text()).toBe('main')
    expect(wrapper.getComponent(AheadBehind).text()).toBe(SHELL_COPY.clean)
    expect(wrapper.get('.ml-auto').text()).toBe(SHELL_COPY.encoding)
    expect(wrapper.get('footer').element.children).toHaveLength(3)
  })
})
