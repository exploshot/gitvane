import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { defineComponent, h, ref } from 'vue'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import { retryCredentialStore } from '@/api/credentialStore'
import { useCredentialStoreFocusRetry } from '@/composables/useCredentialStoreFocusRetry'
import { CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS } from '@/constants/credentialStore'
import { useProvidersStore } from '@/stores/providers'
import { useMessagesStore } from '@/stores/messages'

vi.mock('@/api/credentialStore', () => ({
  retryCredentialStore: vi.fn(async (reload: () => void | Promise<void>) => { await reload() }),
}))

enableAutoUnmount(afterEach)
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })
beforeEach(() => {
  setActivePinia(createPinia())
  vi.mocked(retryCredentialStore).mockClear()
  vi.spyOn(useProvidersStore(), 'loadAccounts').mockResolvedValue()
  vi.useFakeTimers()
})

function mountSurface(waiting = true) {
  const unavailable = ref(waiting)
  const reload = vi.fn(async () => { unavailable.value = false })
  const component = defineComponent({
    setup() {
      useCredentialStoreFocusRetry(() => unavailable.value, reload)
      return () => h('div')
    },
  })
  const wrapper = mount(component)
  return { unavailable, reload, wrapper }
}

it('retries the shared credential store once and reloads every waiting surface after focus', async () => {
  const surfaces = Array.from({ length: 4 }, () => mountSurface())
  const ready = mountSurface(false)
  window.dispatchEvent(new Event('focus'))
  document.dispatchEvent(new Event('visibilitychange'))
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  await flushPromises()
  expect(retryCredentialStore).toHaveBeenCalledTimes(1)
  expect(useProvidersStore().loadAccounts).toHaveBeenCalledTimes(1)
  for (const surface of surfaces) expect(surface.reload).toHaveBeenCalledTimes(1)
  expect(ready.reload).not.toHaveBeenCalled()
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  expect(retryCredentialStore).toHaveBeenCalledTimes(1)
})

it('waits for visibility and drops an unmounted waiting surface', async () => {
  const hidden = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
  const removed = mountSurface()
  const active = mountSurface()
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  expect(retryCredentialStore).not.toHaveBeenCalled()
  removed.wrapper.unmount()
  hidden.mockReturnValue('visible')
  document.dispatchEvent(new Event('visibilitychange'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  expect(retryCredentialStore).toHaveBeenCalledTimes(1)
  expect(removed.reload).not.toHaveBeenCalled()
  expect(active.reload).toHaveBeenCalledTimes(1)
})

it('does not reload a waiting surface removed while account refresh is pending', async () => {
  let finishAccounts: (() => void) | undefined
  vi.mocked(useProvidersStore().loadAccounts).mockImplementationOnce(() => new Promise<void>(resolve => {
    finishAccounts = resolve
  }))
  const removed = mountSurface()
  const active = mountSurface()
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  removed.wrapper.unmount()
  finishAccounts?.()
  await flushPromises()
  expect(removed.reload).not.toHaveBeenCalled()
  expect(active.reload).toHaveBeenCalledOnce()
})

it('publishes one focus retry failure from the provider action with the consumer mounted', async () => {
  vi.mocked(retryCredentialStore).mockRejectedValueOnce(new Error('keychain unavailable'))
  const providers = useProvidersStore()
  const retryWaitingAccounts = vi.spyOn(providers, 'retryWaitingAccounts')
  mountSurface()
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  await flushPromises()
  expect(retryWaitingAccounts).toHaveBeenCalledOnce()
  const failures = useMessagesStore().items.filter(item => item.key === 'credential-store:focus-retry')
  expect(failures).toHaveLength(1)
  expect(failures[0]?.count).toBe(1)
})
