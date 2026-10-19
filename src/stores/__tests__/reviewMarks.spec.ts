import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, expect, it, vi } from 'vitest'
import { useMessagesStore } from '@/stores/messages'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import type { ReviewAnalysisScope, WorkspaceReview } from '@/types/generated/bindings'

const marks = vi.hoisted(() => ({ listReviewMarks: vi.fn(), setReviewMark: vi.fn(), clearReviewMark: vi.fn() }))
vi.mock('@/api/reviewMarks', () => marks)

const review: WorkspaceReview = { connectionId: 'connection', remoteId: 'repository', fullPath: 'group/repository', number: 1 }
const scope: ReviewAnalysisScope = {
  providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
  pullRequestId: 'pull-request', baseOid: 'b'.repeat(40), headOid: 'a'.repeat(40),
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  marks.listReviewMarks.mockResolvedValue({ current: [], olderHead: [] })
})

it('publishes one activate failure from the store action', async () => {
  marks.listReviewMarks.mockRejectedValueOnce(new Error('Mark load failed'))
  const store = useReviewMarksStore()

  await store.activate(review, scope)

  expect(store.error).toBe('Mark load failed')
  expect(useMessagesStore().items).toMatchObject([{ text: 'Mark load failed', count: 1 }])
})

it('publishes one toggle failure from the store action', async () => {
  const store = useReviewMarksStore()
  await store.activate(review, scope)
  marks.setReviewMark.mockRejectedValueOnce(new Error('Mark update failed'))

  await store.toggle({ kind: 'file', fileId: 'file' })

  expect(store.error).toBe('Mark update failed')
  expect(useMessagesStore().items).toMatchObject([{ text: 'Mark update failed', count: 1 }])
})

it('dismisses a successful mark toggle only for the retried node', async () => {
  const store = useReviewMarksStore()
  await store.activate(review, scope)
  marks.setReviewMark.mockRejectedValueOnce(new Error('First failed'))
    .mockRejectedValueOnce(new Error('Second failed'))
    .mockResolvedValueOnce({ current: [], olderHead: [] })
  await store.toggle({ kind: 'file', fileId: 'first' })
  await store.toggle({ kind: 'file', fileId: 'second' })
  await store.toggle({ kind: 'file', fileId: 'first' })
  expect(useMessagesStore().items.map(item => item.text)).toEqual(['Second failed'])
})
