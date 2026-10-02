import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'
import type { DiffFile, ReviewAnchor } from '@/types/generated/bindings'

const api = vi.hoisted(() => ({ getReviewFileDiff: vi.fn() }))

vi.mock('@/api/reviewAnalysis', () => ({
  ...api,
  ReviewAnalysisApiError: class extends Error {},
}))

const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)

function anchor(fileId: string, lineStart = 1): ReviewAnchor {
  return {
    filePath: `${fileId}.ts`, side: 'new', lineStart, lineEnd: lineStart,
    baseOid, headOid, contextHash: 'a'.repeat(64), targetHash: 'b'.repeat(64),
  }
}

function diff(fileId: string): DiffFile {
  return {
    context: {
      id: fileId, target: { kind: 'treeToTree', oldSha: baseOid, newSha: headOid },
      oldPathBytes: null, newPathBytes: null, oldLineCount: 1, newLineCount: 1,
    },
    contextUnavailableReason: null, oldPath: `${fileId}.ts`, newPath: `${fileId}.ts`,
    status: 'modified', binary: false, hunks: [],
  }
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: Error) => void
  const promise = new Promise<T>((accept, refuse) => { resolve = accept; reject = refuse })
  return { promise, resolve, reject }
}

function activate(head = headOid) {
  const store = useReviewAnalysisStore()
  const analysis = reviewAnalysis({
    scope: {
      providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
      pullRequestId: 'pr', baseOid, headOid: head,
    },
    intent: 'Review', summary: 'Review', confidence: null, stacks: [], files: [], fileTree: [],
  })
  store.activate(analysis.scope).analysis = analysis
  return store
}

beforeEach(() => {
  setActivePinia(createPinia())
  api.getReviewFileDiff.mockReset()
})

describe('NGG-939 review card request supersession', () => {
  it('serializes cards while fencing the selected result from earlier requests', async () => {
    const first = deferred<DiffFile>()
    const latest = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValueOnce(first.promise).mockReturnValueOnce(latest.promise)
    const store = activate()
    const firstSelection = store.selectAnchor(anchor('first'), 'first')
    const latestSelection = store.selectAnchor(anchor('latest'), 'latest')
    await flushPromises()
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.active.fileDiffs.first?.loading).toBe(true)
    expect(store.active.fileDiffs.latest?.loading).toBe(true)
    first.resolve(diff('first'))
    await firstSelection
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(2)
    expect(api.getReviewFileDiff.mock.calls[1]?.[1]).toBe('latest')
    const firstJob = api.getReviewFileDiff.mock.calls[0]?.[2]
    const latestJob = api.getReviewFileDiff.mock.calls[1]?.[2]
    expect(firstJob).toEqual({ queryKey: expect.any(String), sequence: 1 })
    expect(latestJob).toEqual({ queryKey: firstJob.queryKey, sequence: 2 })
    expect(store.active.fileDiffs.first?.diff?.newPath).toBe('first.ts')
    expect(store.selectedDiff).toBeNull()
    expect(store.diffLoading).toBe(true)
    latest.resolve(diff('latest'))
    await latestSelection
    expect(store.selectedDiff?.newPath).toBe('latest.ts')
    expect(store.diffLoading).toBe(false)
  })

  it('isolates scheduler supersession between store instances', async () => {
    api.getReviewFileDiff.mockResolvedValue(diff('first'))
    const firstStore = activate()
    await firstStore.selectAnchor(anchor('first'), 'first')
    setActivePinia(createPinia())
    const secondStore = activate()
    await secondStore.selectAnchor(anchor('first'), 'first')
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(2)
    const firstJob = api.getReviewFileDiff.mock.calls[0]?.[2]
    const secondJob = api.getReviewFileDiff.mock.calls[1]?.[2]
    expect(firstJob.queryKey).not.toBe(secondJob.queryKey)
    expect(secondJob.sequence).toBeGreaterThan(firstJob.sequence)
  })

  it('reuses an in-flight file across anchors and its loaded diff on subsequent steps', async () => {
    const pending = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValue(pending.promise)
    const store = activate()
    const first = store.selectAnchor(anchor('same'), 'same')
    const second = store.selectAnchor(anchor('same', 2), 'same')
    await flushPromises()
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    pending.resolve(diff('same'))
    await Promise.all([first, second])
    await store.selectAnchor(anchor('same', 3), 'same')
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.selectedAnchor?.lineStart).toBe(3)
    expect(store.selectedDiff?.newPath).toBe('same.ts')
  })

  it('isolates cached file errors and keeps the latest card loading independently', async () => {
    const first = deferred<DiffFile>()
    const second = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const store = activate()
    const firstSelection = store.selectAnchor(anchor('first'), 'first')
    const secondSelection = store.selectAnchor(anchor('second'), 'second')
    await flushPromises()
    expect(store.active.fileDiffs.second?.loading).toBe(true)
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    first.reject(new Error('first file failed'))
    await firstSelection
    expect(store.active.fileDiffs.first?.error).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
    expect(store.active.fileDiffs.first?.loading).toBe(false)
    expect(store.active.fileDiffs.second?.loading).toBe(true)
    expect(store.active.fileDiffs.second?.error).toBeNull()
    expect(store.diffError).toBeNull()
    second.resolve(diff('second'))
    await Promise.all([firstSelection, secondSelection])
    expect(store.active.fileDiffs.second?.diff?.newPath).toBe('second.ts')
  })

  it('discards pending results when their review scope changes', async () => {
    const pending = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValue(pending.promise)
    const store = activate()
    const oldRecord = store.active
    const first = store.selectAnchor(anchor('first'), 'first')
    await flushPromises()
    activate('3'.repeat(40))
    expect(oldRecord.fileDiffs.first?.loading).toBe(false)
    pending.resolve(diff('first'))
    await first
    expect(oldRecord.fileDiffs.first?.diff).toBeNull()
    expect(store.selectedDiff).toBeNull()
    expect(store.active.fileDiffs).toEqual({})
  })

  it('reuses a pending file when returning from another queued selection', async () => {
    const first = deferred<DiffFile>()
    const abandoned = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValueOnce(first.promise).mockReturnValueOnce(abandoned.promise)
    const store = activate()
    const firstSelection = store.selectAnchor(anchor('first'), 'first')
    const abandonedSelection = store.selectAnchor(anchor('abandoned'), 'abandoned')
    const returnedSelection = store.selectAnchor(anchor('first', 2), 'first')
    await flushPromises()
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    first.resolve(diff('first'))
    await Promise.all([firstSelection, returnedSelection])
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(2)
    expect(store.selectedDiff?.newPath).toBe('first.ts')
    expect(store.selectedAnchor?.lineStart).toBe(2)
    abandoned.resolve(diff('abandoned'))
    await abandonedSelection
    expect(store.active.fileDiffs.abandoned?.diff?.newPath).toBe('abandoned.ts')
    expect(store.selectedDiff?.newPath).toBe('first.ts')
  })

  it('fences an expired request when returning to the same scope', async () => {
    const stale = deferred<DiffFile>()
    const fresh = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValueOnce(stale.promise).mockReturnValueOnce(fresh.promise)
    const store = activate()
    const first = store.selectAnchor(anchor('first'), 'first')
    await flushPromises()
    activate('3'.repeat(40))
    activate()
    const returned = store.selectAnchor(anchor('first', 2), 'first')
    stale.resolve(diff('stale'))
    await first
    expect(store.active.fileDiffs.first?.diff).toBeNull()
    expect(store.active.fileDiffs.first?.loading).toBe(true)
    expect(store.selectedDiff).toBeNull()
    fresh.resolve(diff('first'))
    await returned
    expect(store.selectedDiff?.newPath).toBe('first.ts')
    expect(store.selectedAnchor?.lineStart).toBe(2)
  })

  it('retains a pending file for restore without reopening cleared detail', async () => {
    const pending = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValueOnce(pending.promise)
    const store = activate()
    const selection = store.selectAnchor(anchor('first'), 'first')
    store.clearSelectedDiff()
    pending.resolve(diff('first'))
    await selection
    expect(store.selectedAnchor).toBeNull()
    expect(store.selectedDiff).toBeNull()
    expect(store.diffLoading).toBe(false)
    expect(store.active.fileDiffs.first?.diff?.newPath).toBe('first.ts')
    await store.selectAnchor(anchor('first', 2), 'first')
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.selectedAnchor?.lineStart).toBe(2)
    expect(store.selectedDiff?.newPath).toBe('first.ts')
  })

  it('serializes cards when each action receives its own tracking proxy of the store', async () => {
    const first = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValueOnce(first.promise).mockResolvedValueOnce(diff('second'))
    const store = activate()
    const tracked = () => new Proxy(store, {})
    const firstCard = tracked().ensureFileDiff('first')
    const secondCard = tracked().ensureFileDiff('second')
    await flushPromises()
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    first.resolve(diff('first'))
    await Promise.all([firstCard, secondCard])
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(2)
    expect(store.active.fileDiffs.second?.diff?.newPath).toBe('second.ts')
  })

  it('validates the anchor scope before reusing a cached file', async () => {
    api.getReviewFileDiff.mockResolvedValue(diff('first'))
    const store = activate()
    await store.selectAnchor(anchor('first'), 'first')
    await store.selectAnchor({ ...anchor('first'), headOid: '3'.repeat(40) }, 'first')
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.selectedDiff).toBeNull()
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorScopeMismatch)
  })
})
