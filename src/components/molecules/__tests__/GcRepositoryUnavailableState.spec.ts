import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import { REPOSITORY_UNAVAILABLE_COPY, REPOSITORY_UNAVAILABLE_REASONS } from '@/constants/repositoryUnavailable'

describe('GcRepositoryUnavailableState', () => {
  it('renders recovery guidance for every typed unavailable reason as status', () => {
    expect(REPOSITORY_UNAVAILABLE_REASONS.length).toBeGreaterThan(0)
    for (const reason of REPOSITORY_UNAVAILABLE_REASONS) {
      const wrapper = mount(GcRepositoryUnavailableState, { props: { reason } })
      expect(wrapper.get('[role="status"]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY[reason].title)
      expect(wrapper.text()).toContain(REPOSITORY_UNAVAILABLE_COPY[reason].recovery)
      expect(wrapper.find('[role="alert"]').exists()).toBe(false)
      wrapper.unmount()
    }
  })
})
