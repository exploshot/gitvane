import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import GcLocalPullRequests from '@/components/organisms/GcLocalPullRequests.vue'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'

describe('GcLocalPullRequests', () => {
  it('opens the creation form in a modal', () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const wrapper = mount(GcLocalPullRequests, { props: { open: true }, global: { plugins: [pinia], stubs: { teleport: true } } })
    expect(wrapper.find('[role="dialog"]').exists()).toBe(true)
    expect(wrapper.text()).toContain(LOCAL_PULL_REQUEST_COPY.createTitle)
    wrapper.unmount()
  })
})
