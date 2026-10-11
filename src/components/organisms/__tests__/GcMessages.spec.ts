import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcMessages from '@/components/organisms/GcMessages.vue'
import { useMessagesStore } from '@/stores/messages'

enableAutoUnmount(afterEach)
afterEach(() => vi.unstubAllGlobals())

it('opens a keyboard accessible history and dismisses one message', async () => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  messages.add({ key: 'warning', severity: 'warning', source: 'Branches', text: 'Retry needed', detail: 'The branch moved' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const panel = document.body.querySelector<HTMLElement>('[data-ui="messages.panel"]')
  expect(panel?.getAttribute('role')).toBe('dialog')
  expect(panel?.textContent).toContain('The branch moved')
  panel?.querySelector<HTMLButtonElement>('[data-ui="messages.dismiss"]')?.click()
  await nextTick()
  expect(messages.items).toHaveLength(0)
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  expect(document.body.querySelector('[data-ui="messages.panel"]')).toBeNull()
})

it('copies the detail and clears history', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined)
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  messages.add({ key: 'failure', severity: 'error', source: 'Repository', text: 'Could not refresh', detail: 'scheduler saturated' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  document.body.querySelector<HTMLButtonElement>('[data-ui="messages.copy"]')?.click()
  await flushPromises()
  expect(writeText).toHaveBeenCalledWith('scheduler saturated')
  document.body.querySelector<HTMLButtonElement>('[data-ui="messages.clear"]')?.click()
  await nextTick()
  expect(messages.items).toHaveLength(0)
})

it('focuses the panel after Clear all so Escape closes it', async () => {
  const pinia = createPinia()
  useMessagesStore(pinia).add({ key: 'failure', severity: 'error', source: 'Repository', text: 'Could not refresh' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  document.body.querySelector<HTMLButtonElement>('[data-ui="messages.clear"]')?.click()
  await nextTick()
  const panel = document.body.querySelector<HTMLElement>('[data-ui="messages.panel"]')
  expect(document.activeElement).toBe(panel)
  panel?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  await nextTick()
  expect(document.body.querySelector('[data-ui="messages.panel"]')).toBeNull()
  expect(document.activeElement).toBe(wrapper.get('[data-ui="messages.trigger"]').element)
})
