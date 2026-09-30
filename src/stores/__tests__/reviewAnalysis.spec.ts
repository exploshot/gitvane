import { watch } from 'vue'
import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ReviewAnalysisApiError } from '@/api/reviewAnalysis'
import { REVIEW_REPOSITORY_UNAVAILABLE } from '@/constants/reviewRepository'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY,
  REVIEW_CAPTURE_COPY,
  REVIEW_CAPTURE_REFUSAL_FIELDS,
  REVIEW_CAPTURE_REFUSAL_KIND,
  REVIEW_CAPTURE_SYNC_REFUSALS,
  REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS,
} from '@/constants/reviewAnalysis'
import type { ReviewCaptureRefusal } from '@/constants/reviewAnalysis'
import { REVIEW_PAGE_PIN_LIMIT, REVIEW_RECORD_LIMIT, reviewAnalysisMessage, reviewAnalysisScopeKey, useReviewAnalysisStore, validManifest, validPage } from '@/stores/reviewAnalysis'
import { REVIEW_PAGE_WINDOW_RADIUS } from '@/constants/reviewAnalysis'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useToastStore } from '@/stores/toasts'
import { reviewAnalysis, reviewFile, reviewStack } from '@/tests/support/reviewAnalysisFixtures'
import type { DiffFile, DiffTarget, IpcError, ReviewAnalysis, ReviewAnalysisManifest, ReviewAnalysisPage, ReviewAnchor, WorkspaceReview } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  analyzePullRequest: vi.fn(),
  fixtureAnalysis: vi.fn(),
  getReviewAnalysisManifest: vi.fn(),
  getReviewAnalysisPage: vi.fn(),
  getReviewDensity: vi.fn(),
  setReviewDensity: vi.fn(),
  getReviewNodeExpansions: vi.fn(),
  setReviewNodeExpanded: vi.fn(),
  rankPullRequestInbox: vi.fn(),
  getReviewFileDiff: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({ Channel: class { onmessage = vi.fn() } }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const review: WorkspaceReview = { connectionId: 'connection-1', remoteId: 'remote-1', fullPath: 'team/project', number: 4 }
const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
let pages: ReviewAnalysisPage[] = []

function paged(plan: ReviewAnalysis): ReviewAnalysisManifest {
  const stacks = plan.stacks.length > 0 || plan.files.length === 0 ? plan.stacks
    : [reviewStack({ id: 'test-stack', title: 'Test stack', explanation: '', fileIds: plan.files.map(file => file.id) })]
  pages = stacks.map((stack, ordinal) => ({
    generation: 'test-generation',
    ordinal,
    nextOrdinal: ordinal + 1 < stacks.length ? ordinal + 1 : null,
    stack,
    files: stack.fileIds.map(id => {
      const file = plan.files.find(candidate => candidate.id === id)
      if (file === undefined) throw new Error(id)
      return file
    }),
    fileTree: plan.fileTree.find(tree => tree.stackId === stack.id) ?? { stackId: stack.id, tree: { branches: [] } },
    relations: plan.relations.filter(relation => stack.fileIds.includes(relation.fromNodeId.fileId)),
  }))
  return {
    schemaVersion: plan.schemaVersion, generation: 'test-generation', scope: plan.scope, intent: plan.intent, summary: plan.summary,
    confidence: plan.confidence, orderRuleVersion: plan.orderRuleVersion,
    orderRuleDigest: plan.orderRuleDigest, relationsTruncated: plan.relationsTruncated,
    stackIds: stacks.map(stack => stack.id), fileIds: plan.files.map(file => file.id),
    fileTreeStackIds: stacks.map(stack => stack.id),
  }
}

function analysis(head: string = headOid): ReviewAnalysis {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pr-1', baseOid, headOid: head },
    intent: 'Review request handling.', summary: 'Inspect the changed request path.', confidence: null,
    stacks: [], files: [], fileTree: [],
  })
}

function anchor(overrides: Partial<ReviewAnchor> = {}): ReviewAnchor {
  return {
    filePath: 'src/request.ts',
    side: 'new',
    lineStart: 1,
    lineEnd: 1,
    baseOid,
    headOid,
    contextHash: 'a'.repeat(64),
    targetHash: 'b'.repeat(64),
    ...overrides,
  }
}

function diffFile(target: DiffTarget): DiffFile {
  return {
    context: { id: 'context-1', target, oldPathBytes: null, newPathBytes: null, oldLineCount: 1, newLineCount: 1 },
    contextUnavailableReason: null,
    oldPath: 'src/request.ts',
    newPath: 'src/request.ts',
    status: 'modified',
    binary: false,
    hunks: [],
  }
}

beforeEach(() => {
  setActivePinia(createPinia())
  for (const command of Object.values(mockCommands)) command.mockReset()
  mockCommands.getReviewDensity.mockResolvedValue(ok('1x'))
  mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([]))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(null))
  pages = []
  mockCommands.getReviewAnalysisManifest.mockImplementation(async (...args) => {
    const result = await mockCommands.fixtureAnalysis(...args)
    return result.data === null ? ok(null) : ok(paged(result.data as ReviewAnalysis))
  })
  mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ok(pages[ordinal]))
})

describe('review analysis store', () => {
  it('leaves the resolving phase after a reloaded webview loses its progress channel', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.fixtureAnalysis.mockImplementation(() => new Promise(() => {}))
      const store = useReviewAnalysisStore()
      const loading = store.load(review, headOid)
      expect(store.active.phase).toBe('resolving')
      expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await loading
      expect(store.active.loading).toBe(false)
      expect(store.active.phase).toBeNull()
      expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
    } finally {
      vi.useRealTimers()
    }
  })

  it('finishes an analysis request whose progress channel stops responding', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.analyzePullRequest.mockImplementation(() => new Promise(() => {}))
      const store = useReviewAnalysisStore()
      const analyzing = store.analyze(review, headOid)
      expect(store.active.analyzing).toBe(true)
      expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await analyzing
      expect(store.active.analyzing).toBe(false)
      expect(store.active.phase).toBeNull()
      expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
    } finally {
      vi.useRealTimers()
    }
  })

  it('restores persisted density and expansion overrides from the returned local scope', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewDensity.mockResolvedValue(ok('10x'))
    mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([{ kind: 'file', fileId: 'request' }]))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledWith(review, expect.objectContaining({ onmessage: expect.any(Function) }))
    expect(mockCommands.getReviewDensity).toHaveBeenCalledWith('account-1')
    expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledWith(analysis().scope)
    expect(store.active.density).toBe('10x')
    expect(store.active.expandedNodes).toEqual([{ kind: 'file', fileId: 'request' }])
  })

  it('settles lost preference reads and allows a later load to retry', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
      mockCommands.getReviewDensity.mockImplementationOnce(() => new Promise(() => {}))
      mockCommands.getReviewNodeExpansions.mockImplementationOnce(() => new Promise(() => {}))
      const store = useReviewAnalysisStore()
      const loading = store.load(review, headOid)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.active.preferencesLoading).toBe(true)
      expect(mockCommands.getReviewDensity).toHaveBeenCalledTimes(1)
      expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledTimes(1)

      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await loading
      expect(store.active.preferencesLoading).toBe(false)
      expect(useToastStore().items).toMatchObject([{
        kind: 'error', message: REVIEW_ANALYSIS_COPY.connectionFailed,
      }])

      await store.load(review, headOid)
      expect(mockCommands.getReviewDensity).toHaveBeenCalledTimes(2)
      expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledTimes(2)
      expect(store.active.preferencesLoading).toBe(false)
      expect(useToastStore().items).toEqual([])
    } finally {
      vi.useRealTimers()
    }
  })

  it('blocks density changes until the persisted preference has loaded', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let finishRead!: (value: unknown) => void
    mockCommands.getReviewDensity.mockImplementation(() => new Promise((resolve) => { finishRead = resolve }))
    mockCommands.setReviewDensity.mockResolvedValue(ok('10x'))
    const store = useReviewAnalysisStore()
    const loading = store.load(review, headOid)
    await vi.waitFor(() => expect(store.active.preferencesLoading).toBe(true))

    await store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    expect(store.active.density).toBe('1x')
    expect(mockCommands.setReviewDensity).not.toHaveBeenCalled()

    finishRead(ok('0.1x'))
    await loading
    expect(store.active.preferencesLoading).toBe(false)
    expect(store.active.density).toBe('0.1x')
    await store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    expect(store.active.density).toBe('10x')
    expect(mockCommands.setReviewDensity).toHaveBeenCalledTimes(1)
  })

  it('selects density while saving and restores it when saving fails', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let rejectDensity!: (reason: Error) => void
    mockCommands.setReviewDensity.mockImplementation(() => new Promise((_resolve, reject) => { rejectDensity = reject }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)

    const saving = store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    expect(store.active.density).toBe('10x')

    rejectDensity(new Error('save failed'))
    await saving
    expect(store.active.density).toBe('1x')
    expect(store.active.error).toBeNull()
    expect(useToastStore().items).toMatchObject([{ kind: 'error', message: REVIEW_ANALYSIS_COPY.loadFailed }])
  })

  it('restores the confirmed density after two pending selections both fail', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.setReviewDensity.mockRejectedValue(new Error('save failed'))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)

    const first = store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    const second = store.updateDensity({ providerAccountId: 'account-1', density: '0.1x' })
    expect(store.active.density).toBe('0.1x')

    await Promise.all([first, second])
    expect(store.active.density).toBe('1x')
    expect(store.active.error).toBeNull()
    expect(useToastStore().items).toMatchObject([{ kind: 'error', message: REVIEW_ANALYSIS_COPY.loadFailed }])
  })

  it('waits for the earlier density write before persisting a later selection', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let finishFirst!: (value: unknown) => void
    mockCommands.setReviewDensity
      .mockImplementationOnce(() => new Promise((resolve) => { finishFirst = resolve }))
      .mockResolvedValueOnce(ok('0.1x'))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)

    const first = store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    const second = store.updateDensity({ providerAccountId: 'account-1', density: '0.1x' })
    expect(store.active.density).toBe('0.1x')
    expect(mockCommands.setReviewDensity).toHaveBeenCalledTimes(1)

    finishFirst(ok('10x'))
    await Promise.all([first, second])
    expect(mockCommands.setReviewDensity.mock.calls.map(([request]) => request.density)).toEqual(['10x', '0.1x'])
    expect(store.active.density).toBe('0.1x')
  })

  it('uses the stored expansion list after false removes an override', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.setReviewNodeExpanded.mockResolvedValue(ok([]))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.updateNodeExpanded({ scope: analysis().scope, nodeId: { kind: 'file', fileId: 'request' }, expanded: false })
    expect(store.active.expandedNodes).toEqual([])
  })

  it('drops a late response for a previous review head', async () => {
    let resolveFirst!: (value: unknown) => void
    mockCommands.fixtureAnalysis.mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
    mockCommands.fixtureAnalysis.mockResolvedValueOnce(ok(analysis('3'.repeat(40))))
    const store = useReviewAnalysisStore()
    const first = store.load(review, headOid)
    const second = store.load(review, '3'.repeat(40))
    resolveFirst(ok(analysis()))
    await Promise.all([first, second])
    expect(store.active.analysis?.scope.headOid).toBe('3'.repeat(40))
  })

  it('does not display an analysis whose returned head differs from the active review', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.analysis).toBeNull()
  })

  it('finishes an active analysis request when capture returns a newer head', async () => {
    mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(analysis('3'.repeat(40)))))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(store.active.analyzing).toBe(false)
    expect(store.active.error).toContain('changed')
    expect(useToastStore().items).toMatchObject([{ message: REVIEW_ANALYSIS_COPY.stale }])
  })

  it('invalidates a deferred local diff when analysis scope changes', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let resolveDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise((resolve) => { resolveDiff = resolve }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const selected = store.selectAnchor({ filePath: 'src/old-name.ts', side: 'old', lineStart: 1, lineEnd: 1, baseOid, headOid, contextHash: 'a'.repeat(64), targetHash: 'b'.repeat(64) }, 'rename')
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
    await store.load(review, '3'.repeat(40))
    resolveDiff(ok(null))
    await selected
    expect(store.selectedAnchor).toBeNull()
    expect(store.selectedDiff).toBeNull()
    expect(store.active.fileDiffs).toEqual({})
  })

  it('shares an in-flight file request between section selections', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let resolveDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { resolveDiff = resolve }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const first = store.selectAnchor(anchor(), 'runtime')
    const lastAnchor = anchor({ lineStart: 3, lineEnd: 4 })
    const second = store.selectAnchor(lastAnchor, 'runtime')
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    resolveDiff(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    await Promise.all([first, second])
    expect(store.selectedAnchor).toEqual(lastAnchor)
    expect(store.selectedDiff).not.toBeNull()
    expect(store.diffLoading).toBe(false)
  })

  it('reuses a loaded exact file diff when another section in that file is selected', async () => {
    const plan = analysis()
    plan.files = [reviewFile({ id: 'runtime', path: 'src/request.ts', previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Request',
      lineCoverage: { kind: 'complete' }, sectionTree: null })]
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'runtime')
    await store.selectAnchor(anchor({ lineStart: 3, lineEnd: 4 }), 'runtime')
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.selectedAnchor?.lineStart).toBe(3)
    expect(store.selectedDiff).not.toBeNull()
  })

  it('states why an anchor from an earlier revision cannot load', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor({ baseOid: '9'.repeat(40) }), 'runtime')
    expect(mockCommands.getReviewFileDiff).not.toHaveBeenCalled()
    expect(store.diffLoading).toBe(false)
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorScopeMismatch)
    expect(useToastStore().items).toMatchObject([{
      kind: 'error',
      message: REVIEW_ANALYSIS_COPY.anchorScopeMismatch,
    }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('states a missing provider diff instead of staying blank', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(null))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'runtime')
    expect(store.selectedDiff).toBeNull()
    expect(store.diffLoading).toBe(false)
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorDiffMissing)
    expect(useToastStore().items).toMatchObject([{
      kind: 'error',
      message: REVIEW_ANALYSIS_COPY.anchorDiffMissing,
    }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('states a returned diff that does not match the analyzed revision', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: '9'.repeat(40) })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'runtime')
    expect(store.selectedDiff).toBeNull()
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorTargetMismatch)
    expect(useToastStore().items).toMatchObject([{
      kind: 'error',
      message: REVIEW_ANALYSIS_COPY.anchorTargetMismatch,
    }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('toasts a missing diff once when prefetch and selection share the request', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
    let finishDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finishDiff = resolve }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const prefetch = store.requestVisibleFileDiffs(['a'])
    await flushPromises()
    const selected = store.selectAnchor(anchor({ filePath: 'src/a.ts' }), 'a')
    finishDiff(ok(null))
    await Promise.all([prefetch, selected])
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorDiffMissing)
    expect(useToastStore().items).toMatchObject([{ message: REVIEW_ANALYSIS_COPY.anchorDiffMissing }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('toasts each wrong revision response when the file diff is retried', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: '9'.repeat(40) })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'runtime')
    await store.selectAnchor(anchor(), 'runtime')
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(2)
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorTargetMismatch)
    expect(useToastStore().items).toMatchObject([{ message: REVIEW_ANALYSIS_COPY.anchorTargetMismatch, id: 2 }])
    expect(useToastStore().sequence).toBe(2)
  })

  it('clears the anchor failure once a matching diff arrives', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor({ baseOid: '9'.repeat(40) }), 'runtime')
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorScopeMismatch)
    await store.selectAnchor(anchor(), 'runtime')
    expect(store.diffError).toBeNull()
    expect(store.selectedDiff?.context?.id).toBe('context-1')
    expect(useToastStore().items).toEqual([])
  })

  it('clears an earlier anchor failure when a cached diff matches the scope', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.ensureFileDiff('runtime')
    await store.selectAnchor(anchor({ baseOid: '9'.repeat(40) }), 'runtime')
    expect(useToastStore().items).toHaveLength(1)
    await store.selectAnchor(anchor(), 'runtime')
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.diffError).toBeNull()
    expect(useToastStore().items).toEqual([])
  })

  it('accepts a diff with no context when the provider gave a reason', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok({
      context: null,
      contextUnavailableReason: 'Added file: no surrounding context.',
      oldPath: null,
      newPath: 'src/added.ts',
      status: 'added',
      binary: false,
      hunks: [],
    }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'added')
    expect(store.diffError).toBeNull()
    expect(store.selectedDiff?.context).toBeNull()
  })

  it('offers a sync recovery when the captured head moved under an analysis', async () => {
    mockCommands.analyzePullRequest.mockRejectedValue(captureRefusal('headMoved'))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(store.active.error).toBe(REVIEW_CAPTURE_COPY.headMoved)
    expect(store.active.recovery).toBe('syncAndRetry')
    expect(store.active.analyzing).toBe(false)
  })

  it('offers a sync recovery when a saved plan belongs to an earlier head', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('9'.repeat(40))))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.stale)
    expect(store.active.recovery).toBe('syncAndRetry')
    expect(useToastStore().items).toMatchObject([{
      kind: 'error',
      message: REVIEW_ANALYSIS_COPY.stale,
    }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('reports a missing manifest as an analysis failure', async () => {
    mockCommands.getReviewAnalysisManifest.mockResolvedValueOnce({
      status: 'error', error: { code: 'not_found', message: 'review analysis manifest is missing' },
    })
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
    expect(store.active.recovery).toBeNull()
    expect(useToastStore().items).toMatchObject([{
      kind: 'error', message: REVIEW_ANALYSIS_COPY.loadFailed,
    }])
  })

  it('directs a missing clone during repository resolution to linking', async () => {
    mockCommands.analyzePullRequest.mockResolvedValueOnce({
      status: 'error', error: { code: 'not_found', message: 'linked repository is missing' },
    })
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(store.active.error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    expect(store.active.recovery).toBe('linkLocalRepository')
    expect(useToastStore().items).toMatchObject([{
      kind: 'error', message: REVIEW_REPOSITORY_UNAVAILABLE,
    }])
  })

  it('keeps provider error text out of the toast', async () => {
    const providerMessage = 'provider secret from an IPC failure'
    mockCommands.analyzePullRequest.mockResolvedValueOnce({
      status: 'error', error: { code: 'provider', message: providerMessage },
    })
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    const toast = useToastStore().items[0]
    expect(toast?.message).toBe(REVIEW_ANALYSIS_COPY.providerFailed)
    expect(toast?.details).toBeUndefined()
    expect(JSON.stringify(toast)).not.toContain(providerMessage)
  })
})

function captureRefusal(reason: string): ReviewAnalysisApiError {
  const error = {
    code: 'provider',
    message: REVIEW_ANALYSIS_COPY.loadFailed,
    refusal: { [REVIEW_CAPTURE_REFUSAL_FIELDS.kind]: REVIEW_CAPTURE_REFUSAL_KIND, [REVIEW_CAPTURE_REFUSAL_FIELDS.reason]: reason },
  } as unknown as IpcError
  return new ReviewAnalysisApiError(error)
}

const captureVariants = Object.keys(REVIEW_CAPTURE_COPY) as readonly ReviewCaptureRefusal[]

describe('reviewAnalysisMessage', () => {
  it('gives every declared capture refusal its own copy', () => {
    expect(captureVariants.length).toBeGreaterThan(REVIEW_CAPTURE_SYNC_REFUSALS.length)
    const messages = captureVariants.map((variant) => reviewAnalysisMessage(captureRefusal(variant)).message)
    expect(messages).toEqual(captureVariants.map((variant) => REVIEW_CAPTURE_COPY[variant]))
    expect(new Set(messages).size).toBe(captureVariants.length)
    expect(messages.every((message) => message.length > 0)).toBe(true)
  })

  it('offers the sync recovery for exactly the refusals a sync can clear', () => {
    expect(REVIEW_CAPTURE_SYNC_REFUSALS.length).toBeGreaterThan(0)
    const recoverable = captureVariants.filter((variant) => reviewAnalysisMessage(captureRefusal(variant)).recovery === 'syncAndRetry')
    expect([...recoverable].sort()).toEqual([...REVIEW_CAPTURE_SYNC_REFUSALS].sort())
  })

  it('directs an incomplete provider inventory to repository linking', () => {
    expect(reviewAnalysisMessage(captureRefusal('localRepositoryRequired')).recovery).toBe('linkLocalRepository')
    expect(reviewAnalysisMessage(captureRefusal('localComparisonUnavailable')).recovery).toBe('linkLocalRepository')
    expect(reviewAnalysisMessage(captureRefusal('inventoryProviderTruncated')).recovery).toBe('linkLocalRepository')
  })

  it('maps an unrecognised failure to stable copy with no recovery', () => {
    expect(captureVariants).not.toContain('somethingElse')
    expect(reviewAnalysisMessage(captureRefusal('somethingElse')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.providerFailed, recovery: null })
    expect(reviewAnalysisMessage(new Error('The provider is unreachable.')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.loadFailed, recovery: null })
    expect(reviewAnalysisMessage('not an error'))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.loadFailed, recovery: null })
  })

  it('never accepts an Object.prototype key as a declared capture refusal', () => {
    expect(captureVariants).not.toContain('constructor')
    expect(captureVariants).not.toContain('__proto__')
    expect(reviewAnalysisMessage(captureRefusal('constructor')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.providerFailed, recovery: null })
    expect(reviewAnalysisMessage(captureRefusal('__proto__')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.providerFailed, recovery: null })
  })
})

it('over-budget preparation stays failed and has distinct recovery copy', async () => {
  const error: IpcError = {
    code: 'review_repository_rejected',
    message: 'budget refusal',
    refusal: { kind: 'reviewRepository', reason: { kind: 'overBudget', resource: 'diskBytes' } },
  }
  mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError(error))
  const store = useReviewAnalysisStore()
  await store.analyze(review, headOid)
  expect(store.active.analysis).toBeNull()
  expect(store.active.analyzing).toBe(false)
  expect(store.active.error).toContain(REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY)
  expect(store.active.recovery).toBe('linkLocalRepository')
  const offline = reviewAnalysisMessage(new ReviewAnalysisApiError({
    ...error, refusal: { kind: 'reviewRepository', reason: { kind: 'offline' } },
  }))
  expect(offline.message).not.toContain(REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY)
})

function visibleDiffAnalysis(): ReviewAnalysis {
  const plan = analysis()
  plan.files = ['a', 'b', 'c'].map(id => reviewFile({
    id, path: `src/${id}.ts`, previousPath: null, reviewPriority: 'primary',
    changeKind: 'runtime', explanation: id, lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  return plan
}

it('bounds resident scopes and releases a closed review tab', async () => {
  const scopeCount = REVIEW_RECORD_LIMIT + 2
  const reviews = Array.from({ length: scopeCount }, (_, index) => ({ ...review, number: index + 1 }))
  mockCommands.fixtureAnalysis.mockImplementation(async (context: WorkspaceReview) => {
    const plan = visibleDiffAnalysis()
    plan.scope.pullRequestId = String(context.number)
    return ok(plan)
  })
  const store = useReviewAnalysisStore()
  for (const context of reviews.slice(0, REVIEW_RECORD_LIMIT)) await store.load(context, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  const firstKey = reviewAnalysisScopeKey({ ...analysis().scope, pullRequestId: String(reviews[0]!.number) })
  const secondKey = reviewAnalysisScopeKey({ ...analysis().scope, pullRequestId: String(reviews[1]!.number) })
  await store.load(reviews[0]!, headOid)
  await store.load(reviews[REVIEW_RECORD_LIMIT]!, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  expect(store.records[firstKey]).toBeDefined()
  expect(store.records[secondKey]).toBeUndefined()
  await store.load(reviews[scopeCount - 1]!, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  const activeKey = store.activeScopeKey
  expect(activeKey).not.toBeNull()
  if (activeKey === null) throw new Error('Active review scope is missing')
  const resident = store.records[activeKey]
  expect(resident?.pages[0]).toBeDefined()
  await store.ensureFileDiff('a')
  expect(resident?.fileDiffs.a).toBeDefined()
  const tabs = useReviewTabsStore()
  const tabId = 'bounded-review-tab'
  tabs.register(tabId, reviews[scopeCount - 1]!)
  tabs.close(tabId)
  expect(store.records[activeKey]).toBeUndefined()
  expect(resident?.manifest).toBeNull()
  expect(resident?.pages).toEqual({})
  expect(resident?.fileDiffs).toEqual({})
  expect(Object.keys(store.records).length).toBeLessThanOrEqual(REVIEW_RECORD_LIMIT)
})

it('ignores a late page response after its scope is evicted', async () => {
  const scopeCount = REVIEW_RECORD_LIMIT + 1
  const reviews = Array.from({ length: scopeCount }, (_, index) => ({ ...review, number: index + 1 }))
  mockCommands.fixtureAnalysis.mockImplementation(async (context: WorkspaceReview) => {
    const plan = visibleDiffAnalysis()
    plan.scope.pullRequestId = String(context.number)
    return ok(plan)
  })
  let finishPage!: (value: unknown) => void
  mockCommands.getReviewAnalysisPage.mockImplementationOnce(() => new Promise(resolve => { finishPage = resolve }))
  const store = useReviewAnalysisStore()
  const firstLoad = store.load(reviews[0]!, headOid)
  await vi.waitFor(() => expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1))
  const stalePage = pages[0]
  expect(stalePage).toBeDefined()
  if (stalePage === undefined) throw new Error('Page fixture is missing')
  const firstKey = reviewAnalysisScopeKey({ ...analysis().scope, pullRequestId: String(reviews[0]!.number) })
  const firstRecord = store.records[firstKey]
  expect(firstRecord).toBeDefined()
  for (const context of reviews.slice(1)) await store.load(context, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  expect(store.records[firstKey]).toBeUndefined()
  await store.load(reviews[0]!, headOid)
  const replacement = store.records[firstKey]
  const replacementPage = replacement?.pages[0]
  expect(replacement).toBeDefined()
  expect(replacementPage).toBeDefined()
  finishPage(ok(stalePage))
  await firstLoad
  expect(firstRecord?.pages).toEqual({})
  expect(store.records[firstKey]).toBe(replacement)
  expect(store.records[firstKey]?.pages[0]).toBe(replacementPage)
})

it('keeps a bounded page window across a 3,145-file, 300-stack review and retries one failed page', async () => {
  const fileCount = 3_145
  const stackCount = 300
  const plan = analysis()
  plan.files = Array.from({ length: fileCount }, (_, index) => reviewFile({
    id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
    reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
    lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  plan.stacks = Array.from({ length: stackCount }, (_, index) => reviewStack({
    id: `stack-${index}`, title: `Stack ${index}`, explanation: '',
    fileIds: plan.files.filter((_, fileIndex) => fileIndex % stackCount === index).map(file => file.id),
  }))
  expect(plan.files.length).toBeGreaterThan(3_000)
  expect(plan.stacks.length).toBeGreaterThan(256)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(store.active.manifest?.fileIds).toHaveLength(fileCount)
  expect(Object.keys(store.active.pages).length).toBeGreaterThan(0)
  expect(Object.keys(store.active.pages).length).toBeLessThanOrEqual(3)
  await store.focusStack(150)
  expect(Object.keys(store.active.pages).map(Number).sort((left, right) => left - right)).toEqual([149, 150, 151])
  expect(store.active.analysis?.files.length).toBeLessThan(plan.files.length)
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({
    status: 'error', error: { code: 'transport', message: 'Page unavailable' },
  })
  await store.focusStack(200)
  expect(Object.values(store.active.pageErrors).length).toBeGreaterThan(0)
  const failed = Number(Object.keys(store.active.pageErrors)[0])
  expect(store.active.pageRecoveries[failed]).toBe('retry')
  await store.requestPage(failed, true)
  expect(store.active.pageErrors[failed]).toBeUndefined()
  expect(store.active.pageRecoveries[failed]).toBeUndefined()
  expect(Object.keys(store.active.pages).length).toBeLessThanOrEqual(3)
})

it('evicts pages with drafts while retaining draft anchors for a revisited stack', async () => {
  const stackCount = REVIEW_PAGE_WINDOW_RADIUS * 2 + REVIEW_PAGE_PIN_LIMIT + 6
  const plan = analysis()
  plan.files = Array.from({ length: stackCount }, (_, index) => reviewFile({
    id: `draft-file-${index}`, path: `src/draft-${index}.ts`, previousPath: null,
    reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
    lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  plan.stacks = plan.files.map((file, index) => reviewStack({
    id: `draft-stack-${index}`, title: `Draft stack ${index}`, explanation: '', fileIds: [file.id],
  }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  const drafts = useReviewDraftsStore()
  drafts.records['draft-tab'] = {
    context: review, localRepositoryId: null, repoPath: null, pullRequestId: null,
    draft: null, syncState: 'unavailable', error: null, submitting: false, submitError: null,
    receipt: null, persistedCommentIds: {}, saveGeneration: 0, sessionDraft: null,
  }
  await store.load(review, headOid)
  for (let ordinal = 0; ordinal < stackCount; ordinal += 1) {
    const file = plan.files[ordinal]!
    drafts.upsertSessionComment('draft-tab', baseOid, headOid, {
      path: file.path, side: 'new', lineStart: 1, lineEnd: 1, anchorHeadOid: headOid,
      body: `draft ${ordinal}`,
    })
    await store.focusStack(ordinal)
    expect(Object.keys(store.active.pages).length).toBeLessThanOrEqual(REVIEW_PAGE_WINDOW_RADIUS * 2 + 1 + REVIEW_PAGE_PIN_LIMIT)
  }
  expect(store.active.pages[0]).toBeUndefined()
  expect(drafts.records['draft-tab']?.sessionDraft?.comments).toHaveLength(stackCount)
  await store.focusStack(0)
  expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 0)).toHaveLength(2)
  expect(store.active.pages[0]?.files[0]?.path).toBe(plan.files[0]?.path)
  expect(drafts.records['draft-tab']?.sessionDraft?.comments[0]).toMatchObject({
    path: plan.files[0]?.path, lineStart: 1, body: 'draft 0',
  })
})

it('validates a 20,000-stack manifest with bounded indexed reads', () => {
  const stackCount = 20_000
  const manifest = paged(analysis())
  let indexedReads = 0
  manifest.stackIds = new Proxy(Array.from({ length: stackCount }, (_, index) => `stack-${index}`), {
    get(target, property, receiver) {
      if (typeof property === 'string' && /^\d+$/.test(property)) indexedReads += 1
      return Reflect.get(target, property, receiver)
    },
  })
  manifest.fileTreeStackIds = Array.from(manifest.stackIds)
  expect(manifest.stackIds).toHaveLength(stackCount)
  expect(validManifest(manifest)).toBe(true)
  expect(indexedReads).toBeLessThanOrEqual(stackCount * 4)
})

it('validates a large page without nested membership scans', () => {
  const fileCount = 1_000
  const plan = analysis()
  plan.files = Array.from({ length: fileCount }, (_, index) => reviewFile({
    id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
    reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
    lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  const stack = reviewStack({ id: 'large-stack', title: 'Large stack', explanation: '', fileIds: plan.files.map(file => file.id) })
  const manifest = paged(analysis())
  manifest.stackIds = [stack.id]
  manifest.fileTreeStackIds = [stack.id]
  manifest.fileIds = plan.files.map(file => file.id)
  const page: ReviewAnalysisPage = {
    generation: manifest.generation, ordinal: 0, nextOrdinal: null, stack, files: plan.files,
    fileTree: { stackId: stack.id, tree: { branches: [] } }, relations: [],
  }
  const stackIncludes = vi.spyOn(stack.fileIds, 'includes')
  const manifestIncludes = vi.spyOn(manifest.fileIds, 'includes')
  expect(validPage(manifest, 0, page)).toBe(true)
  expect(stackIncludes).not.toHaveBeenCalled()
  expect(manifestIncludes).not.toHaveBeenCalled()
})

it('requires re-analysis when a stored stack page fails validation', async () => {
  const plan = visibleDiffAnalysis()
  expect(plan.files).toHaveLength(3)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({
    status: 'error', error: { code: 'validation', message: 'review analysis stack page is missing' },
  })
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(store.active.pageRecoveries[0]).toBe('reanalyze')
  expect(store.active.pageErrors[0]).toBe(REVIEW_ANALYSIS_COPY.invalidPayload)
  expect(useToastStore().items).toMatchObject([{
    kind: 'error',
    message: REVIEW_ANALYSIS_COPY.invalidPayload,
  }])
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
  await store.requestPage(0, true)
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
})

it('requires re-analysis when the manifest disappears during a page read', async () => {
  const plan = visibleDiffAnalysis()
  expect(plan.files).toHaveLength(3)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({
    status: 'error', error: { code: 'not_found', message: 'review analysis manifest is missing' },
  })
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(store.active.pageRecoveries[0]).toBe('reanalyze')
  expect(store.active.pageErrors[0]).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
  expect(useToastStore().items).toMatchObject([{
    kind: 'error', message: REVIEW_ANALYSIS_COPY.loadFailed,
  }])
  await store.requestPage(0, true)
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
})

it('serializes visible diffs, drops superseded pending files and shares selection requests', async () => {
  const plan = visibleDiffAnalysis()
  expect(plan.files).toHaveLength(3)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const finish: Array<(value: unknown) => void> = []
  mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finish.push(resolve) }))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const loadingStates: Array<boolean | undefined> = []
  const stop = watch(() => store.active.fileDiffs.a?.loading, value => { loadingStates.push(value) })
  const first = store.requestVisibleFileDiffs(['a', 'b'])
  await flushPromises()
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.active.fileDiffs.a?.loading).toBe(true)
  const selected = store.selectAnchor(anchor({ filePath: 'src/a.ts' }), 'a')
  const latest = store.requestVisibleFileDiffs(['c'])
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  finish[0]!(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await flushPromises()
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(2)
  expect(mockCommands.getReviewFileDiff.mock.calls.map(call => call[1])).toEqual(['a', 'c'])
  expect(store.active.fileDiffs.b).toBeUndefined()
  finish[1]!(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await Promise.all([first, selected, latest])
  expect(store.active.fileDiffs.a?.diff).not.toBeNull()
  expect(store.active.fileDiffs.c?.loading).toBe(false)
  expect(store.selectedAnchor?.filePath).toBe('src/a.ts')
  expect(loadingStates).toEqual([true, false])
  stop()
})

it('uses prefetched file diffs after clearing the selected detail', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  await store.requestVisibleFileDiffs(['a'])
  store.clearSelectedDiff()
  await store.selectAnchor(anchor({ filePath: 'src/a.ts' }), 'a')
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.selectedDiff).toEqual(store.active.fileDiffs.a?.diff)
})

it('records per-file failures without retrying on each visibility update', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  mockCommands.getReviewFileDiff.mockRejectedValue(new Error('Diff unavailable'))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  await store.requestVisibleFileDiffs(['a'])
  await store.requestVisibleFileDiffs(['a'])
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.active.fileDiffs.a).toEqual({ diff: null, loading: false, error: 'Diff unavailable' })
})

it('drops stale prefetch results and queued files after a scope change', async () => {
  const plan = visibleDiffAnalysis()
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  let finish!: (value: unknown) => void
  mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finish = resolve }))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const pending = store.requestVisibleFileDiffs(['a', 'b'])
  await flushPromises()
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
  await store.load(review, '3'.repeat(40))
  finish(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await pending
  expect(store.active.fileDiffs).toEqual({})
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
})

it('does not issue queued selected-file IPC after its scope expires', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  let finish!: (value: unknown) => void
  mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finish = resolve }))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const prefetch = store.requestVisibleFileDiffs(['a'])
  await flushPromises()
  const selected = store.selectAnchor(anchor({ filePath: 'src/b.ts' }), 'b')
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
  await store.load(review, '3'.repeat(40))
  finish(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await Promise.all([prefetch, selected])
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.active.fileDiffs).toEqual({})
  expect(store.selectedDiff).toBeNull()
})

it('restarts prefetch when visible files arrive during worker shutdown', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const empty = store.requestVisibleFileDiffs([])
  await Promise.resolve()
  const visible = store.requestVisibleFileDiffs(['a'])
  await Promise.all([empty, visible])
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.active.fileDiffs.a?.diff).not.toBeNull()
  expect(store.active.fileDiffs.a?.loading).toBe(false)
})
