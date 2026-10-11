import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it } from 'vitest'

import GcMessageRelay from '@/components/molecules/GcMessageRelay'
import { MESSAGE_COPY } from '@/constants/messages'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

beforeEach(() => setActivePinia(createPinia()))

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

it('does not count a background task and its observing view as two failures', () => {
  const messages = useMessagesStore()
  messages.add({ key: 'scheduler saturated', severity: 'error', source: MESSAGE_COPY.backgroundSource, text: 'scheduler saturated' })
  mount(GcMessageRelay, { props: { message: 'scheduler saturated' } })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(1)
})
