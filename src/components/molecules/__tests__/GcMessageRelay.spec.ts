import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { MESSAGE_COPY, MESSAGE_DEDUPE_MS } from '@/constants/messages'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

beforeEach(() => setActivePinia(createPinia()))
afterEach(() => vi.useRealTimers())

it('moves a changing operation failure to one toast and message without rendering inline text', async () => {
  const wrapper = mount(GcMessageRelay, { props: { message: 'scheduler saturated' } })
  const messages = useMessagesStore()
  const toasts = useToastStore()
  expect(wrapper.text()).toBe('')
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.text).toBe('scheduler saturated')
  expect(toasts.items).toHaveLength(1)
  await wrapper.setProps({ message: 'operation refused' })
  expect(messages.items).toHaveLength(2)
  expect(toasts.items).toHaveLength(2)
})

it('keeps a background failure and an independent relay failure separate when text matches', () => {
  const messages = useMessagesStore()
  messages.add({ key: 'background:fetch:scheduler', severity: 'error', source: MESSAGE_COPY.backgroundSource, text: 'scheduler saturated' })
  mount(GcMessageRelay, { props: { message: 'scheduler saturated' } })
  expect(messages.items).toHaveLength(2)
  expect(messages.items[0]?.text).toBe(messages.items[1]?.text)
  expect(messages.items[0]?.key).not.toBe(messages.items[1]?.key)
})

it('keeps failures from separate relays with identical text as separate entries', () => {
  const messages = useMessagesStore()
  mount(GcMessageRelay, { props: { message: 'scheduler saturated' } })
  mount(GcMessageRelay, { props: { message: 'scheduler saturated' } })
  expect(messages.items).toHaveLength(2)
  expect(messages.items[0]?.key).not.toBe(messages.items[1]?.key)
})

it('counts the same relay key within the window and starts a new entry after expiry', async () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const wrapper = mount(GcMessageRelay, { props: { message: 'scheduler saturated' } })
  const key = messages.items[0]?.key
  await wrapper.setProps({ message: null })
  vi.advanceTimersByTime(MESSAGE_DEDUPE_MS - 1)
  await wrapper.setProps({ message: 'scheduler saturated' })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]).toMatchObject({ key, count: 2 })
  await wrapper.setProps({ message: null })
  vi.advanceTimersByTime(MESSAGE_DEDUPE_MS)
  await wrapper.setProps({ message: 'scheduler saturated' })
  expect(messages.items).toHaveLength(2)
  expect(messages.items[1]).toMatchObject({ key, count: 1 })
})
