import { createPinia } from 'pinia'
import { flushPromises, mount } from '@vue/test-utils'
import { expect, it, vi } from 'vitest'

import GcPullRequestsView from '@/components/views/GcPullRequestsView.vue'
import { PROVIDER_COPY } from '@/constants/providers'

const commands = vi.hoisted(() => ({ listProviderAccounts: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

it('shows restoration pending instead of claiming no accounts before credential loading settles', async () => {
  let release!: (value: unknown) => void
  commands.listProviderAccounts.mockImplementation(() => new Promise(resolve => { release = resolve }))
  const wrapper = mount(GcPullRequestsView, {
    global: { plugins: [createPinia()], stubs: { GcProviderReview: true } },
  })
  expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
  await flushPromises()
  expect(wrapper.get('[data-ui="provider.accounts-loading"]').text()).toBe(PROVIDER_COPY.restoringAccounts)
  expect(wrapper.find('.provider-intro').exists()).toBe(false)
  release({ status: 'ok', data: { accounts: [], unavailable: [] } })
  await flushPromises()
  expect(wrapper.find('[data-ui="provider.accounts-loading"]').exists()).toBe(false)
  expect(wrapper.get('.provider-intro').text()).toBe(PROVIDER_COPY.noAccountsSettings)
  expect(wrapper.find('.provider-connect').exists()).toBe(false)
  wrapper.unmount()
})
