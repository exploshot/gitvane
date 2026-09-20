import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import type { ReviewAnalysis, WorkspaceReview } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  analyzePullRequest: vi.fn(),
  getReviewAnalysis: vi.fn(),
  getReviewDensity: vi.fn(),
  setReviewDensity: vi.fn(),
  getReviewNodeExpansions: vi.fn(),
  setReviewNodeExpanded: vi.fn(),
  rankPullRequestInbox: vi.fn(),
  getReviewFileDiff: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const review: WorkspaceReview = { connectionId: 'connection-1', remoteId: 'remote-1', fullPath: 'team/project', number: 4 }
const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)

function analysis(head: string = headOid): ReviewAnalysis {
  return {
    schemaVersion: 'pr-review-analysis/v1',
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pr-1', baseOid, headOid: head },
    intent: 'Review request handling.', summary: 'Inspect the changed request path.', confidence: null,
    stacks: [], files: [], fileTree: [],
  }
}

beforeEach(() => {
  setActivePinia(createPinia())
  for (const command of Object.values(mockCommands)) command.mockReset()
  mockCommands.getReviewDensity.mockResolvedValue(ok('1x'))
  mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([]))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(null))
})

describe('review analysis store', () => {
  it('restores persisted density and expansion overrides from the returned local scope', async () => {
    mockCommands.getReviewAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewDensity.mockResolvedValue(ok('10x'))
    mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([{ kind: 'file', fileId: 'request' }]))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.getReviewAnalysis).toHaveBeenCalledWith(review)
    expect(mockCommands.getReviewDensity).toHaveBeenCalledWith('account-1')
    expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledWith(analysis().scope)
    expect(store.active.density).toBe('10x')
    expect(store.active.expandedNodes).toEqual([{ kind: 'file', fileId: 'request' }])
  })

  it('uses the stored expansion list after false removes an override', async () => {
    mockCommands.getReviewAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.setReviewNodeExpanded.mockResolvedValue(ok([]))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.updateNodeExpanded({ scope: analysis().scope, nodeId: { kind: 'file', fileId: 'request' }, expanded: false })
    expect(store.active.expandedNodes).toEqual([])
  })

  it('drops a late response for a previous review head', async () => {
    let resolveFirst!: (value: unknown) => void
    mockCommands.getReviewAnalysis.mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
    mockCommands.getReviewAnalysis.mockResolvedValueOnce(ok(analysis('3'.repeat(40))))
    const store = useReviewAnalysisStore()
    const first = store.load(review, headOid)
    const second = store.load(review, '3'.repeat(40))
    resolveFirst(ok(analysis()))
    await Promise.all([first, second])
    expect(store.active.analysis?.scope.headOid).toBe('3'.repeat(40))
  })

  it('does not display an analysis whose returned head differs from the active review', async () => {
    mockCommands.getReviewAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.analysis).toBeNull()
  })

  it('finishes an active analysis request when capture returns a newer head', async () => {
    mockCommands.analyzePullRequest.mockResolvedValue(ok(analysis('3'.repeat(40))))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(store.active.analyzing).toBe(false)
    expect(store.active.error).toContain('changed')
  })

  it('invalidates a deferred local diff when analysis scope changes', async () => {
    mockCommands.getReviewAnalysis.mockResolvedValue(ok(analysis()))
    let resolveDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise((resolve) => { resolveDiff = resolve }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const selected = store.selectAnchor({ filePath: 'src/old-name.ts', side: 'old', lineStart: 1, lineEnd: 1, baseOid, headOid, contextHash: 'a'.repeat(64), targetHash: 'b'.repeat(64) }, 'rename')
    mockCommands.getReviewAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
    await store.load(review, '3'.repeat(40))
    resolveDiff(ok(null))
    await selected
    expect(store.selectedAnchor).toBeNull()
    expect(store.selectedDiff).toBeNull()
  })
})
