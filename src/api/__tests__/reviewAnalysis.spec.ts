import { beforeEach, describe, expect, it, vi } from 'vitest'

import { analyzePullRequest, ReviewAnalysisApiError, getReviewAnalysisManifest, getReviewAnalysisPage, getReviewDensity, getReviewNodeExpansions, getReviewFileDiff, setReviewNodesExpanded } from '@/api/reviewAnalysis'
import { IpcApiError } from '@/api/ipcResult'
import { REVIEW_ANALYSIS_COPY, REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS } from '@/constants/reviewAnalysis'
import type { DiffFile, ReviewAnalysisScope, WorkspaceReview } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  analyzePullRequest: vi.fn(),
  getReviewFileDiff: vi.fn(),
  getReviewAnalysisManifest: vi.fn(),
  getReviewAnalysisPage: vi.fn(),
  getReviewDensity: vi.fn(),
  getReviewNodeExpansions: vi.fn(),
  setReviewNodesExpanded: vi.fn(),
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
  mockCommands.analyzePullRequest.mockReset()
  mockCommands.getReviewFileDiff.mockReset()
  mockCommands.getReviewAnalysisManifest.mockReset()
  mockCommands.getReviewAnalysisPage.mockReset()
  mockCommands.getReviewDensity.mockReset()
  mockCommands.getReviewNodeExpansions.mockReset()
  mockCommands.setReviewNodesExpanded.mockReset()
})

describe('review expansion batch', () => {
  it('sends a bounded node group in one validated IPC request', async () => {
    const nodeIds = [{ kind: 'file' as const, fileId: 'file-1' }, { kind: 'section' as const, fileId: 'file-1', sectionId: 'section-1' }]
    expect(nodeIds.length).toBeGreaterThan(0)
    mockCommands.setReviewNodesExpanded.mockResolvedValue(ok(nodeIds.map(nodeId => ({ nodeId, expanded: true }))))

    await expect(setReviewNodesExpanded({ scope, nodeIds, expanded: true })).resolves.toEqual(
      nodeIds.map(nodeId => ({ nodeId, expanded: true })),
    )

    expect(mockCommands.setReviewNodesExpanded).toHaveBeenCalledTimes(1)
  })
})

describe('review progress channel', () => {
  it('accepts immediate precompute admission without a manifest', async () => {
    mockCommands.analyzePullRequest.mockResolvedValue(ok(null))
    await expect(analyzePullRequest(review, vi.fn())).resolves.toBeNull()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledOnce()
  })

  it('maps rejected analysis, manifest, and page IPC requests to typed errors', async () => {
    vi.useFakeTimers()
    try {
      const rejection = new Error('Webview channel closed')
      const requests = [
        { command: mockCommands.analyzePullRequest, call: () => analyzePullRequest(review, vi.fn()) },
        { command: mockCommands.getReviewAnalysisManifest, call: () => getReviewAnalysisManifest(review, vi.fn()) },
        { command: mockCommands.getReviewAnalysisPage, call: () => getReviewAnalysisPage(review, 0) },
      ]
      for (const { command, call } of requests) {
        command.mockRejectedValue(rejection)
        const error = await call().catch((reason: unknown) => reason)
        expect(error).toBeInstanceOf(ReviewAnalysisApiError)
        expect(error).toMatchObject({ ipcError: { code: 'ipc', message: rejection.message } })
        expect(command).toHaveBeenCalledTimes(1)
        expect(vi.getTimerCount()).toBe(0)
      }
    } finally {
      vi.useRealTimers()
    }
  })

  it('rejects a lost progress channel with a typed transport error', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.getReviewAnalysisManifest.mockImplementation(() => new Promise(() => {}))
      const pending = getReviewAnalysisManifest(review, vi.fn())
      const rejection = expect(pending).rejects.toMatchObject({
        ipcError: { code: 'transport', message: REVIEW_ANALYSIS_COPY.progressLost },
      })
      const typed = expect(pending).rejects.toBeInstanceOf(ReviewAnalysisApiError)
      expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await rejection
      await typed
      expect(vi.getTimerCount()).toBe(0)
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
      const typed = expect(pending).rejects.toBeInstanceOf(ReviewAnalysisApiError)
      expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await rejection
      await typed
      expect(vi.getTimerCount()).toBe(0)
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('review preference reads', () => {
  it('maps rejected ordinary IPC requests and clears their deadlines', async () => {
    vi.useFakeTimers()
    try {
      const rejection = new IpcApiError({ code: 'transport', message: 'Webview disconnected' })
      mockCommands.getReviewDensity.mockRejectedValue(rejection)
      mockCommands.getReviewFileDiff.mockRejectedValue(new Error('IPC unavailable'))
      const density = await getReviewDensity(scope.providerAccountId).catch((reason: unknown) => reason)
      const diff = await getReviewFileDiff(scope, 'file', job, {}).catch((reason: unknown) => reason)
      expect(density).toBeInstanceOf(ReviewAnalysisApiError)
      expect(density).toMatchObject({ ipcError: rejection.ipcError })
      expect(diff).toBeInstanceOf(ReviewAnalysisApiError)
      expect(diff).toMatchObject({ ipcError: { code: 'ipc', message: 'IPC unavailable' } })
      expect(vi.getTimerCount()).toBe(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('rejects both lost IPC responses with typed transport errors', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.getReviewDensity.mockImplementation(() => new Promise(() => {}))
      mockCommands.getReviewNodeExpansions.mockImplementation(() => new Promise(() => {}))
      const densityRequest = getReviewDensity(scope.providerAccountId)
      const expansionsRequest = getReviewNodeExpansions(scope, 0)
      const density = expect(densityRequest).rejects.toMatchObject({
        ipcError: { code: 'transport', message: REVIEW_ANALYSIS_COPY.progressLost },
      })
      const expansions = expect(expansionsRequest).rejects.toMatchObject({
        ipcError: { code: 'transport', message: REVIEW_ANALYSIS_COPY.progressLost },
      })
      const typed = expect(densityRequest).rejects.toBeInstanceOf(ReviewAnalysisApiError)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await Promise.all([density, expansions, typed])
      expect(vi.getTimerCount()).toBe(0)
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('getReviewFileDiff validation', () => {
  it('accepts a null context when contextUnavailableReason is a non-empty string', async () => {
    const diff = baseDiff({ context: null, contextUnavailableReason: 'Added file: no surrounding context.' })
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diff))
    await expect(getReviewFileDiff(scope, 'added', job, {})).resolves.toEqual(diff)
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledWith(scope, 'added', job)
  })

  it('rejects a null context when contextUnavailableReason is absent', async () => {
    const diff = baseDiff({ context: null, contextUnavailableReason: null })
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diff))
    await expect(getReviewFileDiff(scope, 'added', job, {})).rejects.toBeInstanceOf(ReviewAnalysisApiError)
  })

  it('still validates a present context against the treeToTree target shape', async () => {
    const valid = baseDiff()
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(valid))
    await expect(getReviewFileDiff(scope, 'file', job, {})).resolves.toEqual(valid)

    const invalid = baseDiff({ context: { id: 'context-2', target: { kind: 'workdirToIndex' }, oldPathBytes: null, newPathBytes: null, oldLineCount: 1, newLineCount: 1 } })
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(invalid))
    await expect(getReviewFileDiff(scope, 'file', job, {})).rejects.toBeInstanceOf(ReviewAnalysisApiError)
  })
})
