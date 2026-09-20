import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { ReviewDraftTabState } from '@/stores/reviewDrafts'
import type { DiffLine, WorkspaceReview } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  saveReviewDraft: vi.fn(),
  resolveReviewTabRepository: vi.fn(),
  deleteDraftComment: vi.fn(),
  discardReviewDraft: vi.fn(),
  submitReviewDraft: vi.fn(),
  confirmReviewDraftSubmission: vi.fn(),
  reopenUnconfirmedReviewDraft: vi.fn(),
  computeAnchorContextHash: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useReviewDraftsStore } = await import('@/stores/reviewDrafts')
const { useReviewLineComments } = await import('@/composables/useReviewLineComments')

const TAB_ID = 'tab-1'
const BASE_OID = 'a'.repeat(40)
const HEAD_OID = 'b'.repeat(40)
const CONTEXT_HASH = 'resolved-context-hash'

function context(): WorkspaceReview {
  return { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 42 }
}

function seedAvailableRecord(overrides: Partial<ReviewDraftTabState> = {}): void {
  const drafts = useReviewDraftsStore()
  drafts.records[TAB_ID] = {
    context: context(),
    localRepositoryId: 'local-repo-1',
    repoPath: '/repo',
    pullRequestId: 'pr-1',
    draft: null,
    syncState: 'unsynced',
    error: null,
    submitting: false,
    submitError: null,
    receipt: null,
    persistedCommentIds: {},
    saveGeneration: 0,
    ...overrides,
  }
}

function addedLine(newLineno: number): DiffLine {
  return { origin: 'addition', oldLineno: null, newLineno, content: 'line body', rawContent: [] }
}

function makeComments(overrides: Partial<Parameters<typeof useReviewLineComments>[0]> = {}) {
  return useReviewLineComments({
    reviewTabId: () => TAB_ID,
    baseOid: () => BASE_OID,
    headOid: () => HEAD_OID,
    comments: () => [],
    prAuthor: () => 'octocat',
    localAnalysisMode: () => false,
    ...overrides,
  })
}

describe('useReviewLineComments', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.clearAllMocks()
    commands.computeAnchorContextHash.mockResolvedValue({ status: 'ok', data: CONTEXT_HASH })
  })

  it('resolves the context hash before calling upsertComment', async () => {
    seedAvailableRecord()
    const drafts = useReviewDraftsStore()
    const upsertSpy = vi.spyOn(drafts, 'upsertComment')
    const lineComments = makeComments()
    const line = addedLine(12)

    await lineComments.saveLineComment('src/index.ts', line, 'a note')

    const hashOrder = commands.computeAnchorContextHash.mock.invocationCallOrder[0]
    const upsertOrder = upsertSpy.mock.invocationCallOrder[0]
    expect(hashOrder).toBeDefined()
    expect(upsertOrder).toBeDefined()
    expect(hashOrder as number).toBeLessThan(upsertOrder as number)
    expect(upsertSpy).toHaveBeenCalledWith(TAB_ID, BASE_OID, HEAD_OID, CONTEXT_HASH, expect.objectContaining({
      path: 'src/index.ts',
      side: 'new',
      lineStart: 12,
      lineEnd: 12,
      anchorHeadOid: HEAD_OID,
      body: 'a note',
    }))
    expect(lineComments.actionError.value).toBeNull()
  })

  it('refuses to save when baseOid is null', async () => {
    seedAvailableRecord()
    const drafts = useReviewDraftsStore()
    const upsertSpy = vi.spyOn(drafts, 'upsertComment')
    const lineComments = makeComments({ baseOid: () => null })
    const line = addedLine(12)

    await lineComments.saveLineComment('src/index.ts', line, 'a note')

    expect(commands.computeAnchorContextHash).not.toHaveBeenCalled()
    expect(upsertSpy).not.toHaveBeenCalled()
    expect(lineComments.actionError.value).toBeNull()
  })
})
