import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, expect, it } from 'vitest'
import GcIssueTrackerAvatar from '@/components/atoms/GcIssueTrackerAvatar.vue'

enableAutoUnmount(afterEach)

it('renders fallback initials from data without a store', async () => {
  const wrapper = mount(GcIssueTrackerAvatar, { props: { label: 'Ada' } })
  expect(wrapper.text()).toBe('AD')
  expect(wrapper.find('img').exists()).toBe(false)
  await wrapper.setProps({ label: 'Grace Hopper', url: 'blob:avatar' })
  expect(wrapper.get('img').attributes('src')).toBe('blob:avatar')
  expect(wrapper.text()).toBe('')
})

it('emits a decode failure for its owning organism', async () => {
  const wrapper = mount(GcIssueTrackerAvatar, { props: { label: 'Ada', url: 'blob:avatar' } })
  await wrapper.get('img').trigger('error')
  expect(wrapper.emitted('imageError')).toEqual([[]])
})
