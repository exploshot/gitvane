import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ReviewAnalysisApiError, getReviewFileDiff } from '@/api/reviewAnalysis'
import type { DiffFile, ReviewAnalysisScope } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  getReviewFileDiff: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })

const job = { queryKey: 'review-card-diff:test', sequence: 1 }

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
