import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, nextTick, ref } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { credentialBusyRetryDelayMs, useCredentialBusyRetry } from '@/composables/useCredentialBusyRetry'
import { CREDENTIAL_BUSY_RETRY_MAX_ATTEMPTS, CREDENTIAL_STORE_COPY } from '@/constants/credentialStore'
import { REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS } from '@/constants/savedPrViews'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const IDENTITY_KEY = 'credential-busy-retry-spec'
const SETTLE_WINDOW_MS = REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS * 3
const BOUNDED_ATTEMPTS = 6
const scopes: ReturnType<typeof effectScope>[] = []

function setup(reload: () => void | Promise<void>, initiallyBusy = true) {
  const busy = ref(initiallyBusy)
  const scope = effectScope()
  scopes.push(scope)
  scope.run(() => useCredentialBusyRetry(() => busy.value, reload, IDENTITY_KEY))
  return { busy, scope }
}

function deferredReload() {
  const resolvers: (() => void)[] = []
  const reload = vi.fn(() => new Promise<void>(resolve => { resolvers.push(resolve) }))
  return { reload, resolveNext: () => resolvers.shift()?.() }
}

async function toggle(busy: { value: boolean }, value: boolean): Promise<void> {
  busy.value = value
  await nextTick()
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.useFakeTimers()
})

afterEach(() => {
  for (const scope of scopes.splice(0)) scope.stop()
  vi.useRealTimers()
})

describe('useCredentialBusyRetry', () => {
  it('bounds the retry delay', () => {
    expect(credentialBusyRetryDelayMs(0)).toBeLessThan(credentialBusyRetryDelayMs(1))
    expect(credentialBusyRetryDelayMs(CREDENTIAL_BUSY_RETRY_MAX_ATTEMPTS * 10))
      .toBe(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS)
  })

  it('retries while busy, one reload per bounded delay', async () => {
    const reload = vi.fn(async () => undefined)
    setup(reload)
    for (let attempt = 0; attempt < BOUNDED_ATTEMPTS; attempt += 1) {
      const delay = credentialBusyRetryDelayMs(attempt)
      expect(delay).toBeLessThanOrEqual(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS)
      await vi.advanceTimersByTimeAsync(delay - 1)
      expect(reload).toHaveBeenCalledTimes(attempt)
      await vi.advanceTimersByTimeAsync(1)
      expect(reload).toHaveBeenCalledTimes(attempt + 1)
    }
  })

  it('does not retry while not busy and stops when busy ends', async () => {
    const reload = vi.fn(async () => undefined)
    const { busy } = setup(reload, false)
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS)
    expect(reload).not.toHaveBeenCalled()
    await toggle(busy, true)
    await vi.advanceTimersByTimeAsync(credentialBusyRetryDelayMs(0))
    expect(reload).toHaveBeenCalledTimes(1)
    await toggle(busy, false)
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS)
    expect(reload).toHaveBeenCalledTimes(1)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
  })

  it('leaves no timer or reload after dispose', async () => {
    const reload = vi.fn(async () => undefined)
    const { scope } = setup(reload)
    scope.stop()
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS)
    expect(reload).not.toHaveBeenCalled()
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
  })

  it('leaves no timer or reload after dispose while a reload is in flight', async () => {
    const { reload, resolveNext } = deferredReload()
    const { scope } = setup(reload)
    await vi.advanceTimersByTimeAsync(credentialBusyRetryDelayMs(0))
    expect(reload).toHaveBeenCalledTimes(1)
    scope.stop()
    resolveNext()
    await flushPromises()
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS)
    expect(reload).toHaveBeenCalledTimes(1)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
  })

  it('keeps a single chain when busy toggles', async () => {
    const reload = vi.fn(async () => undefined)
    const { busy } = setup(reload)
    await toggle(busy, false)
    await toggle(busy, true)
    await toggle(busy, false)
    await toggle(busy, true)
    await vi.advanceTimersByTimeAsync(credentialBusyRetryDelayMs(0))
    expect(reload).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(credentialBusyRetryDelayMs(1))
    expect(reload).toHaveBeenCalledTimes(2)
  })

  it('keeps a single chain when busy toggles during an in-flight reload', async () => {
    const { reload, resolveNext } = deferredReload()
    const { busy } = setup(reload)
    await vi.advanceTimersByTimeAsync(credentialBusyRetryDelayMs(0))
    expect(reload).toHaveBeenCalledTimes(1)
    await toggle(busy, false)
    await toggle(busy, true)
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS)
    expect(reload).toHaveBeenCalledTimes(1)
    resolveNext()
    await flushPromises()
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS)
    expect(reload).toHaveBeenCalledTimes(2)
    resolveNext()
    await flushPromises()
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS)
    expect(reload).toHaveBeenCalledTimes(3)
  })

  it('gives up with the reload error through the message centre when reload rejects', async () => {
    const failureText = 'inbox reload rejected'
    const reload = vi.fn(async () => { throw new Error(failureText) })
    setup(reload)
    await vi.advanceTimersByTimeAsync(credentialBusyRetryDelayMs(0))
    expect(reload).toHaveBeenCalledTimes(1)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toBe(failureText)
    expect(messages[0]?.severity).toBe('error')
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS * CREDENTIAL_BUSY_RETRY_MAX_ATTEMPTS)
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it('stops at the retry cap and reports through the message centre', async () => {
    const reload = vi.fn(async () => undefined)
    setup(reload)
    await vi.advanceTimersByTimeAsync(SETTLE_WINDOW_MS * CREDENTIAL_BUSY_RETRY_MAX_ATTEMPTS)
    expect(reload).toHaveBeenCalledTimes(CREDENTIAL_BUSY_RETRY_MAX_ATTEMPTS)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toBe(CREDENTIAL_STORE_COPY.busyExhausted)
    expect(messages[0]?.severity).toBe('error')
  })
})
