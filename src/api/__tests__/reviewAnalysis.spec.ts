import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ReviewAnalysisApiError, getReviewAnalysisManifest, getReviewAnalysisPage, getReviewDensity, getReviewNodeExpansions, getReviewFileDiff } from '@/api/reviewAnalysis'
import { REVIEW_ANALYSIS_COPY, REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS } from '@/constants/reviewAnalysis'
import type { DiffFile, ReviewAnalysisScope, WorkspaceReview } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  getReviewFileDiff: vi.fn(),
  getReviewAnalysisManifest: vi.fn(),
  getReviewAnalysisPage: vi.fn(),
  getReviewDensity: vi.fn(),
  getReviewNodeExpansions: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({ Channel: class { onmessage = vi.fn() } }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })

const job = { queryKey: 'review-card-diff:test', sequence: 1 }
const review: WorkspaceReview = { connectionId: 'connection-1', remoteId: 'remote-1', fullPath: 'team/project', number: 4 }

const scope: ReviewAnalysisScope = {
  providerKind: 'gitHub',
  providerAccountId: 'account-1',
  providerRepositoryId: 'repository-1',
  pullRequestId: 'pr-1',
  baseOid: '1'.repeat(40),
  headOid: '2'.repeat(40),
}

function baseDiff(overrides: Partial<DiffFile> = {}): DiffFile {
  return {
    context: { id: 'context-1', target: { kind: 'treeToTree', oldSha: scope.baseOid, newSha: scope.headOid }, oldPathBytes: null, newPathBytes: null, oldLineCount: 1, newLineCount: 1 },
    contextUnavailableReason: null,
    oldPath: 'src/added.ts',
    newPath: 'src/added.ts',
    status: 'added',
    binary: false,
    hunks: [],
    ...overrides,
  }
}

beforeEach(() => {
  mockCommands.getReviewFileDiff.mockReset()
  mockCommands.getReviewAnalysisManifest.mockReset()
  mockCommands.getReviewAnalysisPage.mockReset()
  mockCommands.getReviewDensity.mockReset()
  mockCommands.getReviewNodeExpansions.mockReset()
})

describe('review progress channel', () => {
  it('rejects a lost progress channel with a typed transport error', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.getReviewAnalysisManifest.mockImplementation(() => new Promise(() => {}))
      const pending = getReviewAnalysisManifest(review, vi.fn())
      const rejection = expect(pending).rejects.toMatchObject({
        ipcError: { code: 'transport', message: REVIEW_ANALYSIS_COPY.progressLost },
      })
      expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await rejection
    } finally {
      vi.useRealTimers()
    }
  })

  it('rejects a page request that never returns after its progress channel is lost', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.getReviewAnalysisPage.mockImplementation(() => new Promise(() => {}))
      const pending = getReviewAnalysisPage(review, 0)
      const rejection = expect(pending).rejects.toMatchObject({ ipcError: { code: 'transport' } })
      expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await rejection
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('review preference reads', () => {
  it('rejects both lost IPC responses with typed transport errors', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.getReviewDensity.mockImplementation(() => new Promise(() => {}))
      mockCommands.getReviewNodeExpansions.mockImplementation(() => new Promise(() => {}))
      const density = expect(getReviewDensity(scope.providerAccountId)).rejects.toMatchObject({
        ipcError: { code: 'transport', message: REVIEW_ANALYSIS_COPY.progressLost },
      })
      const expansions = expect(getReviewNodeExpansions(scope)).rejects.toMatchObject({
        ipcError: { code: 'transport', message: REVIEW_ANALYSIS_COPY.progressLost },
      })
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await Promise.all([density, expansions])
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('getReviewFileDiff validation', () => {
  it('accepts a null context when contextUnavailableReason is a non-empty string', async () => {
    const diff = baseDiff({ context: null, contextUnavailableReason: 'Added file: no surrounding context.' })
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diff))
    await expect(getReviewFileDiff(scope, 'added', job)).resolves.toEqual(diff)
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledWith(scope, 'added', job)
  })

  it('rejects a null context when contextUnavailableReason is absent', async () => {
    const diff = baseDiff({ context: null, contextUnavailableReason: null })
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diff))
    await expect(getReviewFileDiff(scope, 'added', job)).rejects.toBeInstanceOf(ReviewAnalysisApiError)
  })

  it('still validates a present context against the treeToTree target shape', async () => {
    const valid = baseDiff()
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(valid))
    await expect(getReviewFileDiff(scope, 'file', job)).resolves.toEqual(valid)

    const invalid = baseDiff({ context: { id: 'context-2', target: { kind: 'workdirToIndex' }, oldPathBytes: null, newPathBytes: null, oldLineCount: 1, newLineCount: 1 } })
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(invalid))
    await expect(getReviewFileDiff(scope, 'file', job)).rejects.toBeInstanceOf(ReviewAnalysisApiError)
  })
})
