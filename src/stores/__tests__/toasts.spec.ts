import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { TOAST_LIMIT } from '@/constants/toasts'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
beforeEach(() => setActivePinia(createPinia()))
it('deduplicates notification keys and does not let stale dismissals remove replacements', () => {
  const store = useToastStore()
  const old = store.show({ key: 'save', kind: 'error', message: 'Disk unavailable', journaled: true })
  const latest = store.show({ key: 'save', kind: 'warning', message: 'Retry needed', journaled: true })
  store.dismiss(old)
  expect(store.items).toHaveLength(1)
  expect(store.items[0]?.id).toBe(latest)
  store.dismiss(latest)
  expect(store.items).toHaveLength(0)
})
it('retains only the most recent distinct notifications', () => {
  const store = useToastStore()
  const submitted = TOAST_LIMIT + 2
  for (let index = 0; index < submitted; index += 1) {
    store.show({ key: `provider-error:${index}`, kind: 'error', message: `Failure ${index}`, journaled: true })
  }

  expect(store.sequence).toBeGreaterThanOrEqual(submitted)
  expect(store.items).toHaveLength(TOAST_LIMIT)
  expect(store.items[0]?.key).toBe(`provider-error:${submitted - TOAST_LIMIT}`)
  expect(store.items.at(-1)?.key).toBe(`provider-error:${submitted - 1}`)
})
it('runs retry only once while pending and preserves a replacement notification', async () => {
  let resolve: () => void = () => { throw new Error('retry did not start') }
  const run = vi.fn(() => new Promise<void>(done => { resolve = done }))
  const store = useToastStore()
  const id = store.show({ key: 'save', kind: 'error', message: 'Failed', journaled: true, action: { label: 'Retry', run } })
  const action = store.act(id)
  await store.act(id)
  expect(run).toHaveBeenCalledTimes(1)
  const replacement = store.show({ key: 'save', kind: 'success', message: 'Saved' })
  resolve()
  await action
  expect(store.items[0]?.id).toBe(replacement)
  expect(store.items[0]?.busy).toBe(false)
})
it('silently releases a rejected superseded toast action', async () => {
  const store = useToastStore()
  const run = vi.fn().mockRejectedValue({ code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older retry was superseded' })
  const id = store.show({ key: 'retry', kind: 'error', message: 'Retry available', journaled: true,
    action: { label: 'Retry', run } })
  expect(id).toBeGreaterThan(0)
  await store.act(id)
  expect(run).toHaveBeenCalledOnce()
  expect(store.items).toHaveLength(1)
  expect(store.items[0]?.busy).toBe(false)
  expect(useMessagesStore().items).toHaveLength(0)
})
it('retains a failed retry when its action resolves false', async () => {
  const toasts = useToastStore()
  const messages = useMessagesStore()
  const run = vi.fn().mockResolvedValue(false)
  toasts.show({ key: 'review-refresh', kind: 'error', message: 'Review unavailable',
    action: { label: 'Retry', run } })
  expect(messages.items).toHaveLength(1)
  expect(toasts.items).toHaveLength(1)
  const toastId = toasts.items[0]!.id

  await toasts.act(toastId)

  expect(run).toHaveBeenCalledOnce()
  expect(messages.items).toHaveLength(1)
  expect(toasts.items).toMatchObject([{ id: toastId, busy: false }])
})
