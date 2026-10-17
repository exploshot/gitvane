import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { defineComponent } from 'vue'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import { useCredentialWarnings } from '@/composables/useCredentialWarnings'
import { CREDENTIAL_WARNING_KEY } from '@/constants/credentialStore'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'

const windowMocks = vi.hoisted(() => ({ listen: vi.fn(), stop: vi.fn() }))
vi.mock('@tauri-apps/api/core', async importOriginal => ({
  ...await importOriginal<typeof import('@tauri-apps/api/core')>(), isTauri: vi.fn(() => true),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ listen: windowMocks.listen }) }))

enableAutoUnmount(afterEach)
beforeEach(() => { windowMocks.listen.mockReset(); windowMocks.stop.mockReset() })

function setup() {
  const pinia = createPinia()
  const providers = useProvidersStore(pinia)
  const subscribeCredentialWarnings = vi.spyOn(providers, 'subscribeCredentialWarnings')
  const wrapper = mount(defineComponent({ setup() { useCredentialWarnings(); return () => null } }),
    { global: { plugins: [pinia] } })
  return { wrapper, messages: useMessagesStore(pinia), subscribeCredentialWarnings }
}

it('publishes one warning from the provider listener with the full consumer mounted', async () => {
  let publish: ((event: { payload: unknown }) => void) | undefined
  windowMocks.listen.mockImplementation(async (_name, handler) => {
    publish = handler
    return windowMocks.stop
  })
  const { wrapper, messages, subscribeCredentialWarnings } = setup()
  await flushPromises()
  expect(subscribeCredentialWarnings).toHaveBeenCalledOnce()
  publish?.({ payload: 'credential helper failed' })
  expect(messages.items.filter(item => item.key === CREDENTIAL_WARNING_KEY)).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(1)
  wrapper.unmount()
  expect(windowMocks.stop).toHaveBeenCalledOnce()
})

it('publishes one listener setup failure from the provider action', async () => {
  windowMocks.listen.mockRejectedValueOnce(new Error('listener unavailable'))
  const { messages, subscribeCredentialWarnings } = setup()
  await flushPromises()
  expect(subscribeCredentialWarnings).toHaveBeenCalledOnce()
  expect(messages.items.filter(item => item.key === CREDENTIAL_WARNING_KEY)).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(1)
})
