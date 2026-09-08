import { createPinia } from 'pinia'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import GcToastHost from '@/components/organisms/GcToastHost.vue'
import { TOAST_SUCCESS_MS, useToastStore } from '@/stores/toasts'
enableAutoUnmount(afterEach)
beforeEach(() => vi.useFakeTimers())
afterEach(() => vi.useRealTimers())
it('keeps errors and warnings accessible and persistent with retry and dismiss controls', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  const retry = vi.fn(async () => {})
  store.show({ key: 'error', kind: 'error', message: 'Save failed', action: { label: 'Retry', run: retry } })
  store.show({ key: 'warning', kind: 'warning', message: 'View partially restored' })
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS * 2)
  expect(wrapper.get('[role="alert"]').text()).toContain('Save failed')
  expect(wrapper.get('[role="status"]').text()).toContain('partially restored')
  await wrapper.get('[role="alert"] button').trigger('click')
  expect(retry).toHaveBeenCalledTimes(1)
  await wrapper.get('[role="alert"] [aria-label="Dismiss notification"]').trigger('click')
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
})
it('pauses success dismissal while hovered or focused', async () => {
  const pinia = createPinia()
  const store = useToastStore(pinia)
  store.show({ key: 'saved', kind: 'success', message: 'Saved' })
  const wrapper = mount(GcToastHost, { global: { plugins: [pinia] } })
  await wrapper.get('[role="status"]').trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS * 2)
  expect(store.items).toHaveLength(1)
  await wrapper.get('[role="status"]').trigger('mouseleave')
  await wrapper.get('[role="status"]').trigger('focusin')
  await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS * 2)
  expect(store.items).toHaveLength(1)
  await wrapper.get('[role="status"]').trigger('focusout')
  await vi.advanceTimersByTimeAsync(TOAST_SUCCESS_MS)
  await nextTick()
  expect(store.items).toHaveLength(0)
})
