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
const stepCount = 64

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

describe('NGG-939 review card request coalescing', () => {
  it('keeps one IPC active and submits only the latest of more than 32 pending cards', async () => {
    const first = deferred<DiffFile>()
    const latest = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValueOnce(first.promise).mockReturnValueOnce(latest.promise)
    const store = activate()
    const requests = [store.selectAnchor(anchor('first'), 'first')]
    for (let index = 0; index < stepCount; index += 1) {
      requests.push(store.selectAnchor(anchor(`step-${index}`), `step-${index}`))
    }
    expect(requests).toHaveLength(stepCount + 1)
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.active.fileDiffs[`step-${stepCount - 1}`]?.loading).toBe(true)
    expect(store.active.fileDiffs['step-0']?.loading).toBe(false)
    first.resolve(diff('first'))
    await vi.waitFor(() => expect(api.getReviewFileDiff).toHaveBeenCalledTimes(2))
    expect(api.getReviewFileDiff.mock.calls[1]?.[1]).toBe(`step-${stepCount - 1}`)
    latest.resolve(diff(`step-${stepCount - 1}`))
    await Promise.all(requests)
    expect(store.selectedDiff?.newPath).toBe(`step-${stepCount - 1}.ts`)
    expect(store.diffLoading).toBe(false)
  })

  it('reuses an in-flight file across anchors and its loaded diff on subsequent steps', async () => {
    const pending = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValue(pending.promise)
    const store = activate()
    const first = store.selectAnchor(anchor('same'), 'same')
    const second = store.selectAnchor(anchor('same', 2), 'same')
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    pending.resolve(diff('same'))
    await Promise.all([first, second])
    await store.selectAnchor(anchor('same', 3), 'same')
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.selectedAnchor?.lineStart).toBe(3)
    expect(store.selectedDiff?.newPath).toBe('same.ts')
  })

  it('retains file errors and loading separately and continues after a superseded failure', async () => {
    const first = deferred<DiffFile>()
    const second = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const store = activate()
    const firstSelection = store.selectAnchor(anchor('first'), 'first')
    const secondSelection = store.selectAnchor(anchor('second'), 'second')
    expect(store.active.fileDiffs.second?.loading).toBe(true)
    first.reject(new Error('first file failed'))
    await vi.waitFor(() => expect(api.getReviewFileDiff).toHaveBeenCalledTimes(2))
    expect(store.active.fileDiffs.first?.error).toContain('first file failed')
    expect(store.active.fileDiffs.first?.loading).toBe(false)
    expect(store.active.fileDiffs.second?.loading).toBe(true)
    expect(store.active.fileDiffs.second?.error).toBeNull()
    expect(store.diffError).toBeNull()
    second.resolve(diff('second'))
    await Promise.all([firstSelection, secondSelection])
    expect(store.active.fileDiffs.second?.diff?.newPath).toBe('second.ts')
  })

  it('drops queued cards when their review scope changes', async () => {
    const pending = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValue(pending.promise)
    const store = activate()
    const first = store.selectAnchor(anchor('first'), 'first')
    const queued = store.selectAnchor(anchor('queued'), 'queued')
    activate('3'.repeat(40))
    pending.resolve(diff('first'))
    await Promise.all([first, queued])
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.selectedDiff).toBeNull()
    expect(store.active.fileDiffs).toEqual({})
  })

  it('returns to the active file without submitting the superseded pending card', async () => {
    const pending = deferred<DiffFile>()
    api.getReviewFileDiff.mockReturnValue(pending.promise)
    const store = activate()
    const first = store.selectAnchor(anchor('first'), 'first')
    const abandoned = store.selectAnchor(anchor('abandoned'), 'abandoned')
    const returned = store.selectAnchor(anchor('first', 2), 'first')
    pending.resolve(diff('first'))
    await Promise.all([first, abandoned, returned])
    expect(api.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.selectedDiff?.newPath).toBe('first.ts')
    expect(store.selectedAnchor?.lineStart).toBe(2)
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
