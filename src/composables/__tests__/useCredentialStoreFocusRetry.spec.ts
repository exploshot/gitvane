import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'

import { retryCredentialStore } from '@/api/credentialStore'
import { useCredentialStoreFocusRetry } from '@/composables/useCredentialStoreFocusRetry'
import GcPullRequestInbox from '@/components/organisms/GcPullRequestInbox.vue'
import { CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import type { ProviderAccountUnavailable } from '@/types/generated/bindings'

vi.mock('@/api/credentialStore', () => ({
  retryCredentialStore: vi.fn(async (reload: () => void | Promise<void>) => { await reload() }),
}))

enableAutoUnmount(afterEach)
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })
beforeEach(() => {
  setActivePinia(createPinia())
  vi.mocked(retryCredentialStore).mockClear()
  const pending: ProviderAccountUnavailable = {
    connectionId: 'github|waiting', detail: 'waiting for approval', errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE,
    credentialStoreReason: 'promptPending', canDisconnect: true,
  }
  const providers = useProvidersStore()
  providers.accountStates = [{ kind: 'credentialPending', account: pending }]
  vi.spyOn(providers, 'loadAccounts').mockImplementation(async () => { providers.accountStates = [] })
  const inbox = usePullRequestInboxStore()
  vi.spyOn(inbox, 'initialize').mockResolvedValue()
  vi.spyOn(inbox, 'retryLoad').mockResolvedValue()
  vi.useFakeTimers()
})

function mountInbox() {
  const wrapper = mount(GcPullRequestInbox)
  expect(wrapper.find('[data-ui="provider.no-accounts"]').exists()).toBe(false)
  return wrapper
}

it('retries the shared credential store once for two mounted inboxes after focus', async () => {
  mountInbox()
  mountInbox()
  window.dispatchEvent(new Event('focus'))
  document.dispatchEvent(new Event('visibilitychange'))
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  await flushPromises()
  expect(retryCredentialStore).toHaveBeenCalledOnce()
  expect(useProvidersStore().loadAccounts).toHaveBeenCalledOnce()
  expect(usePullRequestInboxStore().retryLoad).toHaveBeenCalledTimes(2)
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  expect(retryCredentialStore).toHaveBeenCalledOnce()
})

it('waits for visibility and drops an unmounted inbox', async () => {
  const hidden = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
  const removed = mountInbox()
  mountInbox()
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  expect(retryCredentialStore).not.toHaveBeenCalled()
  removed.unmount()
  hidden.mockReturnValue('visible')
  document.dispatchEvent(new Event('visibilitychange'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  expect(retryCredentialStore).toHaveBeenCalledOnce()
  expect(usePullRequestInboxStore().retryLoad).toHaveBeenCalledOnce()
})

it('does not reload an inbox removed while account refresh is pending', async () => {
  let finishAccounts: (() => void) | undefined
  vi.mocked(useProvidersStore().loadAccounts).mockImplementationOnce(() => new Promise<void>(resolve => {
    finishAccounts = resolve
  }))
  const removed = mountInbox()
  mountInbox()
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  removed.unmount()
  finishAccounts?.()
  await flushPromises()
  expect(usePullRequestInboxStore().retryLoad).toHaveBeenCalledOnce()
})

it('publishes one focus retry failure from the provider action with the inbox mounted', async () => {
  vi.mocked(retryCredentialStore).mockRejectedValueOnce(new Error('keychain unavailable'))
  const providers = useProvidersStore()
  const retryWaitingAccounts = vi.spyOn(providers, 'retryWaitingAccounts')
  mountInbox()
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
  await flushPromises()
  expect(retryWaitingAccounts).toHaveBeenCalledOnce()
  const failures = useMessagesStore().items.filter(item => item.key === 'credential-store:focus-retry')
  expect(failures).toHaveLength(1)
  expect(failures[0]?.count).toBe(1)
})

function mountWaitingSurface(reload: () => Promise<void>, waiting: () => boolean = () => true) {
  return mount(defineComponent({ setup() {
    useCredentialStoreFocusRetry(waiting, reload)
    return () => h('div')
  } }))
}

async function focusAndDebounce(): Promise<void> {
  window.dispatchEvent(new Event('focus'))
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
}

it('replays a surface that starts waiting during an active credential retry', async () => {
  let finishAccounts!: () => void
  vi.mocked(useProvidersStore().loadAccounts).mockImplementationOnce(() => new Promise<void>(resolve => {
    finishAccounts = resolve
  }))
  let trackerWaiting = false
  const initialReload = vi.fn(async () => {})
  const trackerReload = vi.fn(async () => { trackerWaiting = false })
  mountWaitingSurface(initialReload)
  mountWaitingSurface(trackerReload, () => trackerWaiting)
  await focusAndDebounce()
  expect(retryCredentialStore).toHaveBeenCalledOnce()
  expect(initialReload).not.toHaveBeenCalled()
  trackerWaiting = true
  finishAccounts()
  await flushPromises()
  expect(initialReload).toHaveBeenCalledOnce()
  expect(trackerReload).toHaveBeenCalledOnce()
  expect(trackerWaiting).toBe(false)
  expect(retryCredentialStore).toHaveBeenCalledOnce()
})

it('runs one more retry for a focus that arrives while a retry is still pending', async () => {
  let finishReload: (() => void) | undefined
  const reload = vi.fn<() => Promise<void>>()
    .mockImplementationOnce(() => new Promise<void>(resolve => { finishReload = resolve }))
    .mockResolvedValue()
  mountWaitingSurface(reload)
  await focusAndDebounce()
  expect(reload).toHaveBeenCalledOnce()
  await focusAndDebounce()
  await focusAndDebounce()
  expect(reload).toHaveBeenCalledOnce()
  finishReload?.()
  await flushPromises()
  expect(reload).toHaveBeenCalledTimes(2)
  expect(retryCredentialStore).toHaveBeenCalledTimes(2)
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS * 10)
  await flushPromises()
  expect(reload).toHaveBeenCalledTimes(2)
})

it('does not repeat a retry that settles still pending without a new focus', async () => {
  let finishReload: (() => void) | undefined
  const reload = vi.fn<() => Promise<void>>()
    .mockImplementationOnce(() => new Promise<void>(resolve => { finishReload = resolve }))
    .mockResolvedValue()
  mountWaitingSurface(reload)
  await focusAndDebounce()
  finishReload?.()
  await flushPromises()
  await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS * 10)
  await flushPromises()
  expect(reload).toHaveBeenCalledOnce()
  expect(retryCredentialStore).toHaveBeenCalledOnce()
})
