import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'

import { MESSAGE_DEDUPE_MS, MESSAGE_LIMIT } from '@/constants/messages'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

beforeEach(() => {
  setActivePinia(createPinia())
  vi.useRealTimers()
})

it('deduplicates errors within the window and updates one toast', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const input = { key: 'repo:failure', severity: 'error' as const, source: 'Repository', text: 'Failure' }
  messages.add(input)
  vi.advanceTimersByTime(MESSAGE_DEDUPE_MS - 1)
  messages.add({ ...input, source: 'Branches', text: 'Branches failed' })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(2)
  expect(messages.items[0]?.source).toBe('Branches')
  expect(toasts.items).toHaveLength(1)
  expect(toasts.items[0]?.message).toContain('2')
  messages.markRead()
  expect(messages.unread.error).toBe(0)
  messages.add(input)
  expect(messages.unread.error).toBe(1)
})

it('starts a new history entry after the window and bounds retained messages', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const input = { key: 'repo:failure', severity: 'info' as const, source: 'Repository', text: 'Failure' }
  messages.add(input)
  vi.advanceTimersByTime(MESSAGE_DEDUPE_MS)
  messages.add(input)
  expect(messages.items).toHaveLength(2)
  for (let index = 0; index < MESSAGE_LIMIT; index += 1) {
    messages.add({ ...input, key: `info:${index}` })
  }
  expect(messages.items).toHaveLength(MESSAGE_LIMIT)
  expect(messages.items[0]?.key).toBe('info:0')
  messages.dismiss(messages.items[0]!.id)
  expect(messages.items).toHaveLength(MESSAGE_LIMIT - 1)
  messages.clear()
  expect(messages.items).toHaveLength(0)
})

it('shows informational messages in a toast and the footer history', () => {
  const messages = useMessagesStore()
  const toasts = useToastStore()
  const before = Date.now()
  messages.add({ key: 'status', severity: 'info', source: 'Workspace', text: 'Scan complete' })
  expect(messages.items[0]?.timestamp).toBeGreaterThanOrEqual(before)
  expect(messages.unread.info).toBe(1)
  expect(toasts.items).toMatchObject([{ kind: 'success', message: 'Scan complete' }])
})

it('coalesces the same backend detail observed by two surfaces', () => {
  vi.useFakeTimers()
  const messages = useMessagesStore()
  const toasts = useToastStore()
  messages.add({ key: 'repository:scheduler', severity: 'error', source: 'Repository', text: 'scheduler saturated' })
  vi.advanceTimersByTime(MESSAGE_DEDUPE_MS - 1)
  messages.add({ key: 'graph:scheduler', severity: 'error', source: 'Graph', text: 'scheduler saturated' })
  expect(messages.items).toHaveLength(1)
  expect(messages.items[0]?.count).toBe(1)
  expect(toasts.items).toHaveLength(1)
})
