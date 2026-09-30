import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { describe, expect, it } from 'vitest'

import GcLocalPullRequests from '@/components/organisms/GcLocalPullRequests.vue'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'

describe('GcLocalPullRequests', () => {
  it('compiles and renders the empty repository branch', () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const wrapper = mount(GcLocalPullRequests, { global: { plugins: [pinia] } })
    expect(wrapper.text()).toContain(LOCAL_PULL_REQUEST_COPY.noRepository)
    wrapper.unmount()
  })
})
