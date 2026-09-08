import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { useToastStore } from '@/stores/toasts'
beforeEach(() => setActivePinia(createPinia()))
it('deduplicates notification keys and does not let stale dismissals remove replacements', () => {
  const store = useToastStore()
  const old = store.show({ key: 'save', kind: 'error', message: 'Disk unavailable' })
  const latest = store.show({ key: 'save', kind: 'warning', message: 'Retry needed' })
  store.dismiss(old)
  expect(store.items).toHaveLength(1)
  expect(store.items[0]?.id).toBe(latest)
  store.dismiss(latest)
  expect(store.items).toHaveLength(0)
})
it('runs retry only once while pending and preserves a replacement notification', async () => {
  let resolve: () => void = () => { throw new Error('retry did not start') }
  const run = vi.fn(() => new Promise<void>(done => { resolve = done }))
  const store = useToastStore()
  const id = store.show({ key: 'save', kind: 'error', message: 'Failed', action: { label: 'Retry', run } })
  const action = store.act(id)
  await store.act(id)
  expect(run).toHaveBeenCalledTimes(1)
  const replacement = store.show({ key: 'save', kind: 'success', message: 'Saved' })
  resolve()
  await action
  expect(store.items[0]?.id).toBe(replacement)
  expect(store.items[0]?.busy).toBe(false)
})
