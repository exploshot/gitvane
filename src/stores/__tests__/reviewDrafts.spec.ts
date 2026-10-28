import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, watchEffect } from 'vue'

import { MAX_REVIEW_COMPOSER_BODIES_PER_PR, REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { REVIEW_REPOSITORY_AUTHORIZATION, REVIEW_REPOSITORY_UNAVAILABLE } from '@/constants/reviewRepository'
import { IpcApiError } from '@/api/ipcResult'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useWorkspaceStore } from '@/stores/workspace'
import type { ReviewDraftTabState } from '@/stores/reviewDrafts'
import type { DiffLine, DraftCommentDto, ReviewDraftDto, SaveReviewDraftRequest, WorkspaceReview } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  saveReviewDraft: vi.fn(),
  resolveReviewTabRepository: vi.fn().mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } }),
  resolveReviewPullRequestId: vi.fn(),
  deleteDraftComment: vi.fn(),
  discardReviewDraft: vi.fn(),
  submitReviewDraft: vi.fn(),
  confirmReviewDraftSubmission: vi.fn(),
  reopenUnconfirmedReviewDraft: vi.fn(),
  reconcileReviewDraftSubmission: vi.fn(),
  computeAnchorContextHash: vi.fn(),
  reconcileReviewDraftAnchors: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))

const { useReviewDraftsStore } = await import('@/stores/reviewDrafts')
const { useReviewLineComments } = await import('@/composables/useReviewLineComments')

const TAB_ID = 'tab-1'


const NGG_341_LOCAL_REPOSITORY_ID = 'ngg-341-pending-local-repo-id'
const PLACEHOLDER_CONTEXT_HASH = 'placeholder-context-hash'

function context(): WorkspaceReview {
  return { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 42 }
}

// see NGG-232 m7: submitDraft now resolves the real ProviderRepository from
// the dashboard store instead of fabricating webUrl/canWrite; seed it here.
function seedProviderRepository(): void {
  usePullRequestDashboardStore().setRepository({
    connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', webUrl: 'https://example.test/octo/repo', canWrite: true,
  })
}

function draft(overrides: Partial<ReviewDraftDto> = {}): ReviewDraftDto {
  return {
    id: 'draft-1',
    pullRequestId: 'pr-1',
    localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID,
    worktreeId: null,
    baseOid: 'a'.repeat(40),
    headOid: 'b'.repeat(40),
    state: 'drafting',
    verdict: 'pending',
    body: '',
    updatedAt: 0,
    comments: [],
    ...overrides,
  }
}

function comment(overrides: Partial<DraftCommentDto> = {}): DraftCommentDto {
  return {
    id: 'comment-1',
    reviewDraftId: 'draft-1',
    path: 'src/index.ts',
    side: 'new',
    lineStart: 10,
    lineEnd: 10,
    contextHash: PLACEHOLDER_CONTEXT_HASH,
    body: 'left a note',
    anchorHeadOid: 'b'.repeat(40),
    anchorState: 'fresh',
    updatedAt: 0,
    ...overrides,
  }
}


function seedAvailableRecord(store: ReturnType<typeof useReviewDraftsStore>, overrides: Partial<ReviewDraftTabState> = {}, id = TAB_ID): void {
  store.records[id] = {
    context: context(),
    localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID,
    repoPath: null,
    pullRequestId: 'pr-1',
    draft: null,
    syncState: 'unsynced',
    error: null,
    submitting: false,
    submitError: null,
    receipt: null,
    persistedCommentIds: {},
    saveGeneration: 0,
    draftGeneration: 0,
    sessionDraft: null,
    ...overrides,
  }
}

beforeEach(() => {
  vi.resetAllMocks()
  commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pull-request-42' })
  setActivePinia(createPinia())
})

afterEach(() => {
  const store = useReviewDraftsStore()
  for (const timer of Object.values(store.timers)) {
    if (timer !== undefined) clearTimeout(timer)
  }
})

describe('review draft repository authorization', () => {
  it('keeps an ungranted repository distinct from a missing repository', async () => {
    const store = useReviewDraftsStore()
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'grant denied',
    } })
    await store.register(TAB_ID, context())
    expect(store.records[TAB_ID].syncState).toBe('authorization')
    expect(store.records[TAB_ID].error).toBe(REVIEW_REPOSITORY_AUTHORIZATION)
    expect(useMessagesStore().items.filter(item => item.text === REVIEW_REPOSITORY_AUTHORIZATION)).toHaveLength(1)
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'not_found', message: 'repository missing',
    } })
    await store.refreshRepository(TAB_ID)
    expect(store.records[TAB_ID].syncState).toBe('unavailable')
    expect(store.records[TAB_ID].error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    expect(useMessagesStore().items.filter(item => item.text === REVIEW_REPOSITORY_UNAVAILABLE)).toHaveLength(1)
  })

  it('dismisses a repository binding failure after refreshing that repository', async () => {
    const store = useReviewDraftsStore()
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'not_found', message: 'Repository missing',
    } }).mockResolvedValueOnce({ status: 'ok', data: {
      localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, repoPath: '/path', grantRecoveryCount: 0,
    } })
    await store.register(TAB_ID, context())
    expect(useMessagesStore().items).toHaveLength(1)

    await store.refreshRepository(TAB_ID)
    expect(store.records[TAB_ID]?.localRepositoryId).not.toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })
})

describe('review draft failure publication', () => {
  it('publishes a save failure once from the store action', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft() })
    commands.saveReviewDraft.mockResolvedValueOnce({ status: 'error', error: { code: 'storage', message: 'Save failed' } })

    expect(await store.saveDraftNow(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.error).toBe('Save failed')
    expect(useMessagesStore().items).toMatchObject([{ text: 'Save failed', count: 1 }])
  })

  it('dismisses only the saved draft failure after that draft succeeds', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft() })
    seedAvailableRecord(store, { draft: draft({ id: 'draft-2' }) }, 'tab-2')
    commands.saveReviewDraft.mockResolvedValueOnce({ status: 'error', error: { code: 'storage', message: 'First save failed' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'storage', message: 'Second save failed' } })
      .mockImplementationOnce(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: { ...request, state: 'drafting' } }))

    expect(await store.saveDraftNow(TAB_ID)).toBe(false)
    expect(await store.saveDraftNow('tab-2')).toBe(false)
    expect(useMessagesStore().items).toHaveLength(2)
    expect(await store.saveDraftNow(TAB_ID)).toBe(true)
    expect(useMessagesStore().items).toMatchObject([{ text: 'Second save failed' }])
  })

  it('publishes an anchor failure once while preserving the rejection', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { repoPath: '/path' })
    commands.computeAnchorContextHash.mockResolvedValueOnce({ status: 'error', error: { code: 'storage', message: 'Anchor failed' } })

    await expect(store.resolveAnchorContextHash(TAB_ID, 'src/index.ts', 'new', 1, 'a'.repeat(40), 'b'.repeat(40)))
      .rejects.toBeInstanceOf(IpcApiError)
    expect(useMessagesStore().items).toMatchObject([{ text: 'Anchor failed', count: 1 }])
  })

  it('retries a blocked session comment and dismisses its failure after saving', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { localRepositoryId: null, pullRequestId: null, syncState: 'unavailable' })
    let blocked = true
    const line: DiffLine = { origin: 'addition', oldLineno: null, newLineno: 3,
      content: 'line body', rawContent: [] }
    const messages = useMessagesStore()
    expect(await store.saveLineComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), 'src/index.ts',
      line, 'retry this', () => blocked, () => true)).toBe(false)
    const failed = messages.items[0]
    expect(failed?.action?.label).toBe(REVIEW_DRAFT_COPY.retryComment)
    expect(failed?.action?.disabled?.()).toBe(true)
    blocked = false
    await messages.act(failed!.id)
    expect(store.records[TAB_ID]?.sessionDraft?.comments).toHaveLength(1)
    expect(store.records[TAB_ID]?.sessionDraft?.comments[0]?.body).toBe('retry this')
    expect(messages.items).toHaveLength(0)
  })

  it('retries a failed anchor lookup from the comment message and dismisses it on success', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { repoPath: '/path' })
    const line: DiffLine = { origin: 'addition', oldLineno: null, newLineno: 3,
      content: 'line body', rawContent: [] }
    commands.computeAnchorContextHash.mockResolvedValueOnce({ status: 'error', error: {
      code: 'storage', message: 'Anchor failed',
    } }).mockResolvedValueOnce({ status: 'ok', data: PLACEHOLDER_CONTEXT_HASH })
    const messages = useMessagesStore()
    expect(await store.saveLineComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), 'src/index.ts',
      line, 'retry this', () => false, () => true)).toBe(false)
    const failed = messages.items[0]
    expect(messages.items).toHaveLength(1)
    expect(failed?.action?.label).toBe(REVIEW_DRAFT_COPY.retryComment)
    await messages.act(failed!.id)
    expect(commands.computeAnchorContextHash).toHaveBeenCalledTimes(2)
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(1)
    expect(messages.items).toHaveLength(0)
  })

  it('drops late anchor results and failures after the draft tab closes', async () => {
    const store = useReviewDraftsStore()
    for (const response of [
      { status: 'ok', data: 'late hash' },
      { status: 'error', error: { code: 'storage', message: 'Anchor failed' } },
    ]) {
      seedAvailableRecord(store, { repoPath: '/path' })
      let finish!: (value: typeof response) => void
      commands.computeAnchorContextHash.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))

      const pending = store.resolveAnchorContextHash(TAB_ID, 'src/index.ts', 'new', 1, 'a'.repeat(40), 'b'.repeat(40))
      await store.close(TAB_ID)
      finish(response)

      await expect(pending).resolves.toBeNull()
      expect(useMessagesStore().items).toHaveLength(0)
    }
  })
})

describe('review draft head reconciliation', () => {
  it('publishes one reanchor failure without storing unread error state', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { repoPath: '/path', draft: draft({ comments: [comment()] }) })
    commands.saveReviewDraft.mockImplementation(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: {
      ...request, state: 'drafting', comments: request.comments,
    } }))
    commands.reconcileReviewDraftAnchors.mockResolvedValue({ status: 'error', error: { code: 'diff', message: 'Reanchor failed' } })

    expect(await store.reconcileOnHeadMove(TAB_ID, 'a'.repeat(40), 'd'.repeat(40))).toBe(false)

    const published = useMessagesStore().items.filter(item => item.text === 'Reanchor failed')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('saves the new head, re-anchors pending comments, and exposes orphaned drafts', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { repoPath: '/path', draft: draft({ comments: [comment()] }) })
    commands.saveReviewDraft.mockImplementation(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: {
      ...request, state: 'drafting', comments: request.comments.map(entry => ({ ...entry, anchorState: 'stale' })),
    } }))
    commands.reconcileReviewDraftAnchors.mockResolvedValue({ status: 'ok', data: { outcomes: [{
      kind: 'orphaned', commentId: 'comment-1', previous: {}, reason: 'missing', snippet: {},
    }] } })
    const nextHead = 'd'.repeat(40)
    expect(await store.reconcileOnHeadMove(TAB_ID, 'a'.repeat(40), nextHead)).toBe(true)
    expect(commands.saveReviewDraft).toHaveBeenCalledWith(expect.objectContaining({ headOid: nextHead }))
    expect(commands.reconcileReviewDraftAnchors).toHaveBeenCalledWith('/path', 'draft-1')
    expect(store.orphanedAnchors[TAB_ID]).toEqual(['comment-1'])
  })
})

describe('useReviewDraftsStore register', () => {
  it('keeps repository guidance when repository resolution rejects with a typed grant error', async () => {
    commands.resolveReviewTabRepository.mockRejectedValueOnce(new IpcApiError({
      code: 'repository_not_in_session', message: 'Grant lost',
    }))
    const store = useReviewDraftsStore()
    await store.register(TAB_ID, context())
    expect(store.records[TAB_ID].syncState).toBe('authorization')
    expect(store.records[TAB_ID].error).toBe(REVIEW_REPOSITORY_AUTHORIZATION)
  })

  it('gates persistence closed when no local repository id resolves (NGG-232, current production behavior)', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { message: 'not found' } })
    const store = useReviewDraftsStore()
    await store.register(TAB_ID, context())
    expect(store.records[TAB_ID]).toBeDefined()
    expect(store.records[TAB_ID]?.localRepositoryId).toBeNull()
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('not found')
    expect(store.records[TAB_ID]?.persistedCommentIds).toEqual({})
    expect(store.ensureDraft(TAB_ID, 'a'.repeat(40), 'b'.repeat(40))).toBeNull()
  })

  it('leaves record.error null and syncState not unavailable when resolution is ok', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } })
    const store = useReviewDraftsStore()
    await store.register(TAB_ID, context())
    const record = store.records[TAB_ID]
    expect(record?.error).toBeNull()
    expect(record?.syncState).not.toBe('unavailable')
  })

  it('ignores repository resolution that completes after the tab record was replaced', async () => {
    let resolveRepository: (value: { status: 'ok'; data: { localRepositoryId: string; repoPath: string } }) => void = () => {}
    commands.resolveReviewTabRepository.mockImplementation(() => new Promise((resolve) => { resolveRepository = resolve }))
    const store = useReviewDraftsStore()
    const pending = store.register(TAB_ID, context())
    const replacement = { ...store.records[TAB_ID]!, error: 'replacement' }
    store.records[TAB_ID] = replacement
    const storedReplacement = store.records[TAB_ID]!

    resolveRepository({ status: 'ok', data: { localRepositoryId: 'late', repoPath: '/late' } })
    await pending

    expect(store.records[TAB_ID]).toBe(storedReplacement)
    expect(storedReplacement.localRepositoryId).toBeNull()
    expect(storedReplacement.repoPath).toBeNull()
    expect(storedReplacement.error).toBe('replacement')
  })

  it('refreshes an unavailable repository without discarding session comments', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { localRepositoryId: null, repoPath: null, syncState: 'unavailable' })
    const comment = store.upsertSessionComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10,
      anchorHeadOid: 'b'.repeat(40), body: 'keep this',
    })
    expect(comment).not.toBeNull()
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } })

    await store.refreshRepository(TAB_ID)

    expect(store.records[TAB_ID]?.localRepositoryId).toBe('repo-id')
    expect(store.records[TAB_ID]?.sessionDraft?.comments).toHaveLength(1)
  })

  it('makes a review durable after auto-link without a dashboard or inbox row', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { localRepositoryId: null, repoPath: null, pullRequestId: null, syncState: 'unavailable' })
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } })
    expect(store.isDurable(TAB_ID)).toBe(false)

    await store.refreshRepository(TAB_ID)

    expect(store.records[TAB_ID]?.pullRequestId).toBe('pull-request-42')
    expect(commands.resolveReviewPullRequestId).toHaveBeenCalledWith(context())
    expect(store.isDurable(TAB_ID)).toBe(true)
    expect(store.ensureDraft(TAB_ID, 'a'.repeat(40), 'b'.repeat(40))).not.toBeNull()
  })

  it('registers a review from a restored tab as durable without loaded lists', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } })
    const store = useReviewDraftsStore()

    await store.register(TAB_ID, context())

    expect(store.records[TAB_ID]?.pullRequestId).toBe('pull-request-42')
    expect(commands.resolveReviewPullRequestId).toHaveBeenCalledWith(context())
    expect(store.isDurable(TAB_ID)).toBe(true)
  })

  it('retries a missing durable PR ID once after the review finishes loading', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path', grantRecoveryCount: 0 } })
    commands.resolveReviewPullRequestId
      .mockResolvedValueOnce({ status: 'error', error: { message: 'sync stored the PR first' } })
      .mockResolvedValue({ status: 'ok', data: 'synced-pr-id' })
    const store = useReviewDraftsStore()
    await store.register(TAB_ID, context())
    expect(store.isDurable(TAB_ID)).toBe(false)

    await store.retryPullRequestIdAfterLoad(TAB_ID)
    await store.retryPullRequestIdAfterLoad(TAB_ID)

    expect(store.records[TAB_ID]?.pullRequestId).toBe('synced-pr-id')
    expect(store.isDurable(TAB_ID)).toBe(true)
    expect(commands.resolveReviewPullRequestId).toHaveBeenCalledTimes(2)
  })

  it('keeps the one retry when review detail loads before initial ID resolution finishes', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path', grantRecoveryCount: 0 } })
    let failInitial: (value: { status: 'error'; error: { message: string } }) => void = () => {}
    commands.resolveReviewPullRequestId
      .mockImplementationOnce(() => new Promise((resolve) => { failInitial = resolve }))
      .mockResolvedValue({ status: 'ok', data: 'synced-pr-id' })
    const store = useReviewDraftsStore()
    const registration = store.register(TAB_ID, context())
    await store.retryPullRequestIdAfterLoad(TAB_ID)
    failInitial({ status: 'error', error: { message: 'sync won the first lookup' } })
    await registration

    await vi.waitFor(() => expect(store.records[TAB_ID]?.pullRequestId).toBe('synced-pr-id'))
    expect(commands.resolveReviewPullRequestId).toHaveBeenCalledTimes(2)
  })

  it('reports damaged saved grants once while using a healthy linked clone', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path', grantRecoveryCount: 2 } })
    const store = useReviewDraftsStore()

    await store.register(TAB_ID, context())

    expect(store.isDurable(TAB_ID)).toBe(true)
    expect(useToastStore().items).toMatchObject([{ kind: 'warning' }])
    expect(useToastStore().items[0]?.message).toContain('2 saved repository access records')
  })

  it('keeps a saved draft state when sync resolves the same repository again', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { localRepositoryId: 'repo-id', repoPath: '/path', pullRequestId: 'pull-request-42', syncState: 'saved', draft: draft({ localRepositoryId: 'repo-id', pullRequestId: 'pull-request-42' }) })
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } })

    await store.refreshRepository(TAB_ID)

    expect(store.records[TAB_ID]?.syncState).toBe('saved')
    expect(store.records[TAB_ID]?.draft).not.toBeNull()
  })

  it('saves an existing draft through the replacement clone after sync relinks it', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      localRepositoryId: 'old-repo',
      repoPath: '/old',
      pullRequestId: 'pull-request-42',
      syncState: 'saved',
      draft: draft({ localRepositoryId: 'old-repo', pullRequestId: 'pull-request-42', worktreeId: 'old-worktree', comments: [comment()] }),
    })
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'replacement-repo', repoPath: '/replacement' } })
    commands.saveReviewDraft.mockImplementation(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: { ...request, state: 'drafting' } }))

    await store.refreshRepository(TAB_ID)
    expect(store.records[TAB_ID]?.draft?.localRepositoryId).toBe('replacement-repo')
    expect(store.records[TAB_ID]?.draft?.worktreeId).toBeNull()
    await vi.waitFor(() => expect(store.records[TAB_ID]?.syncState).toBe('saved'))
    expect(commands.saveReviewDraft).toHaveBeenCalledWith(expect.objectContaining({
      id: 'draft-1',
      localRepositoryId: 'replacement-repo',
      pullRequestId: 'pull-request-42',
      worktreeId: null,
    }))
    expect(store.records[TAB_ID]?.draft?.localRepositoryId).toBe('replacement-repo')
    expect(store.records[TAB_ID]?.syncState).toBe('saved')
  })

  it('keeps the newer clone when an older refresh resolves last', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { localRepositoryId: 'old-repo', repoPath: '/old', pullRequestId: 'pull-request-42' })
    let resolveFirstPullRequest: (value: { status: 'ok'; data: string }) => void = () => {}
    commands.resolveReviewTabRepository
      .mockResolvedValueOnce({ status: 'ok', data: { localRepositoryId: 'old-repo', repoPath: '/old' } })
      .mockResolvedValueOnce({ status: 'ok', data: { localRepositoryId: 'replacement-repo', repoPath: '/replacement' } })
    commands.resolveReviewPullRequestId
      .mockImplementationOnce(() => new Promise((resolve) => { resolveFirstPullRequest = resolve }))
      .mockResolvedValueOnce({ status: 'ok', data: 'pull-request-42' })

    const older = store.refreshRepository(TAB_ID)
    await store.refreshRepository(TAB_ID)
    resolveFirstPullRequest({ status: 'ok', data: 'pull-request-42' })
    await older

    expect(store.records[TAB_ID]?.localRepositoryId).toBe('replacement-repo')
    expect(store.records[TAB_ID]?.repoPath).toBe('/replacement')
  })

  it('keeps an unavailable response newer than a pending repository refresh', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      repoPath: '/path', pullRequestId: 'pr-1', syncState: 'saved',
      draft: { ...draft(), state: 'submitting' },
    })
    seedProviderRepository()
    let resolveRepository: (value: { status: 'ok'; data: { localRepositoryId: string; repoPath: string; grantRecoveryCount: number } }) => void = () => {}
    commands.resolveReviewTabRepository.mockImplementationOnce(() => new Promise((resolve) => { resolveRepository = resolve }))
    commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })

    const refreshing = store.refreshRepository(TAB_ID)
    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    resolveRepository({ status: 'ok', data: {
      localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, repoPath: '/path', grantRecoveryCount: 0,
    } })
    await refreshing

    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is missing')
  })

  it('keeps a newer repository failure when refresh starts unavailable', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      repoPath: '/path', pullRequestId: 'pr-1', syncState: 'unavailable',
      error: 'Repository access was lost', draft: { ...draft(), state: 'submitting' },
    })
    seedProviderRepository()
    let resolveRepository: (value: { status: 'ok'; data: { localRepositoryId: string; repoPath: string; grantRecoveryCount: number } }) => void = () => {}
    commands.resolveReviewTabRepository.mockImplementationOnce(() => new Promise((resolve) => { resolveRepository = resolve }))
    commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is still missing',
    } })

    const refreshing = store.refreshRepository(TAB_ID)
    const generationAtRefresh = store.records[TAB_ID]?.saveGeneration
    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.saveGeneration).toBeGreaterThan(generationAtRefresh!)
    resolveRepository({ status: 'ok', data: {
      localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, repoPath: '/path', grantRecoveryCount: 0,
    } })
    await refreshing

    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is still missing')
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
  })
})

describe('useReviewDraftsStore session comments', () => {
  it('initializes session state on an in-memory record created before the field existed', () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { localRepositoryId: null, syncState: 'unavailable' })
    const record = store.records[TAB_ID]!
    delete (record as Partial<ReviewDraftTabState>).sessionDraft

    const created = store.upsertSessionComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10,
      anchorHeadOid: 'b'.repeat(40), body: 'hot reload note',
    })

    expect(created?.body).toBe('hot reload note')
    expect(record.sessionDraft?.comments).toHaveLength(1)
  })

  it('keeps an unavailable draft in memory without scheduling persistence', () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      localRepositoryId: null,
      pullRequestId: null,
      syncState: 'unavailable',
      error: REVIEW_DRAFT_COPY.unavailable,
    })

    const created = store.upsertSessionComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10,
      anchorHeadOid: 'b'.repeat(40), body: 'session note',
    })

    expect(created).toMatchObject({ path: 'src/index.ts', lineStart: 10, body: 'session note' })
    expect(store.pendingCount(TAB_ID)).toBe(1)
    expect(store.records[TAB_ID]?.sessionDraft?.comments).toHaveLength(1)
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.timers[TAB_ID]).toBeUndefined()
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
  })

  it('retains session comments for the same comparison and clears them on head change', () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { localRepositoryId: null, syncState: 'unavailable' })
    store.upsertSessionComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10,
      anchorHeadOid: 'b'.repeat(40), body: 'session note',
    })

    store.syncSessionIdentity(TAB_ID, 'a'.repeat(40), 'b'.repeat(40))
    expect(store.pendingCount(TAB_ID)).toBe(1)

    store.syncSessionIdentity(TAB_ID, 'a'.repeat(40), 'c'.repeat(40))
    expect(store.pendingCount(TAB_ID)).toBe(0)
    expect(store.records[TAB_ID]?.sessionDraft).toBeNull()
  })
})

describe('useReviewDraftsStore composer bodies', () => {
  const baseOid = 'a'.repeat(40)
  const oldHeadOid = 'b'.repeat(40)
  const newHeadOid = 'c'.repeat(40)
  const path = 'src/index.ts'

  it('prunes a missing anchor after a push and carries a surviving anchor to the new head', () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store)
    store.setComposerBody(TAB_ID, baseOid, oldHeadOid, path, 'new', 10, 'keep this')
    store.setComposerBody(TAB_ID, baseOid, oldHeadOid, path, 'new', 11, 'stale text')
    expect(Object.keys(store.composerBodies[TAB_ID] ?? {})).toHaveLength(2)

    store.syncSessionIdentity(TAB_ID, baseOid, newHeadOid, [{
      path, previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false,
      patch: '@@ -10,1 +10,1 @@\n-old\n+new',
    }])

    expect(store.composerBody(TAB_ID, baseOid, oldHeadOid, path, 'new', 10)).toBe('')
    expect(store.composerBody(TAB_ID, baseOid, newHeadOid, path, 'new', 10)).toBe('keep this')
    expect(store.composerBody(TAB_ID, baseOid, newHeadOid, path, 'new', 11)).toBe('')
    expect(Object.keys(store.composerBodies[TAB_ID] ?? {})).toHaveLength(1)
  })

  it('prunes an anchor removed when the same head is refreshed', () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store)
    store.setComposerBody(TAB_ID, baseOid, newHeadOid, path, 'new', 10, 'no longer in the diff')
    expect(Object.keys(store.composerBodies[TAB_ID] ?? {})).toHaveLength(1)
    store.syncSessionIdentity(TAB_ID, baseOid, newHeadOid, [{
      path, previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false,
      patch: '@@ -12,1 +12,1 @@\n-old\n+new',
    }])

    expect(store.composerBody(TAB_ID, baseOid, newHeadOid, path, 'new', 10)).toBe('')
    expect(Object.keys(store.composerBodies[TAB_ID] ?? {})).toHaveLength(0)
  })

  it('bounds unsaved composer bodies independently for each PR tab', () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store)
    const otherTabId = 'tab-2'
    store.records[otherTabId] = { ...store.records[TAB_ID]!, context: { ...context(), number: 43 } }
    store.setComposerBody(otherTabId, baseOid, newHeadOid, path, 'new', 1, 'other PR')
    for (let line = 1; line <= MAX_REVIEW_COMPOSER_BODIES_PER_PR + 1; line += 1) {
      store.setComposerBody(TAB_ID, baseOid, newHeadOid, path, 'new', line, `draft ${line}`)
    }

    expect(Object.keys(store.composerBodies[TAB_ID] ?? {})).toHaveLength(MAX_REVIEW_COMPOSER_BODIES_PER_PR)
    expect(store.composerBody(TAB_ID, baseOid, newHeadOid, path, 'new', 1)).toBe('')
    expect(store.composerBody(TAB_ID, baseOid, newHeadOid, path, 'new', MAX_REVIEW_COMPOSER_BODIES_PER_PR + 1)).toBe(`draft ${MAX_REVIEW_COMPOSER_BODIES_PER_PR + 1}`)
    expect(store.composerBody(otherTabId, baseOid, newHeadOid, path, 'new', 1)).toBe('other PR')
  })
})

describe('useReviewDraftsStore comment submission (NGG-341-gated)', () => {
  it('upserts a new comment and saves the draft via saveReviewDraft', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store)
    commands.saveReviewDraft.mockImplementation(async (request: SaveReviewDraftRequest) => ({
      status: 'ok', data: draft({ comments: request.comments }),
    }))

    const created = store.upsertComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), PLACEHOLDER_CONTEXT_HASH, {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10, anchorHeadOid: 'b'.repeat(40), body: 'left a note',
    })

    expect(created).not.toBeNull()
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(1)

    const saved = await store.saveDraftNow(TAB_ID)
    expect(saved).toBe(true)
    expect(commands.saveReviewDraft).toHaveBeenCalledTimes(1)
    expect(commands.saveReviewDraft).toHaveBeenCalledWith(expect.objectContaining({
      comments: expect.arrayContaining([expect.objectContaining({ path: 'src/index.ts', body: 'left a note' })]),
    }))
    expect(store.records[TAB_ID]?.syncState).toBe('saved')
    expect(store.records[TAB_ID]?.persistedCommentIds[created?.id ?? '']).toBe(true)
  })

  it('returns the reference held in the reactive container, so a write through it reaches watchers reading the store', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store)

    const created = store.upsertComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), PLACEHOLDER_CONTEXT_HASH, {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10, anchorHeadOid: 'b'.repeat(40), body: 'left a note',
    })
    expect(created).not.toBeNull()
    if (created === null) return

    expect(store.records[TAB_ID]?.draft?.comments.find((entry) => entry.id === created.id)).toBe(created)

    const observed: string[] = []
    const scope = effectScope()
    scope.run(() => {
      watchEffect(() => {
        observed.push(store.records[TAB_ID]?.draft?.comments.find((entry) => entry.id === created.id)?.body ?? '')
      })
    })
    await nextTick()
    expect(observed).toEqual(['left a note'])

    created.body = 'edited through the held reference'
    await nextTick()

    expect(observed.at(-1)).toBe('edited through the held reference')
    scope.stop()
  })
})

describe('useReviewDraftsStore draft comment deletion (NGG-341-gated)', () => {
  it('calls deleteDraftComment for a comment the server has confirmed and removes it locally', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true } })
    commands.deleteDraftComment.mockResolvedValue({ status: 'ok', data: true })
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ comments: [] }) })

    const removed = await store.removeComment(TAB_ID, 'comment-1')

    expect(removed).toBe(true)
    expect(commands.deleteDraftComment).toHaveBeenCalledWith('comment-1')
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(0)
  })

  it('does not restore a deleted comment marker from an older confirmed save', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true },
    })
    let resolveOldSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft
      .mockImplementationOnce(() => new Promise((resolve) => { resolveOldSave = resolve }))
      .mockResolvedValueOnce({ status: 'ok', data: draft({ comments: [] }) })
    commands.deleteDraftComment.mockResolvedValue({ status: 'ok', data: true })

    const oldSave = store.saveDraftNow(TAB_ID)
    expect(await store.removeComment(TAB_ID, 'comment-1')).toBe(true)
    resolveOldSave({ status: 'ok', data: draft({ comments: [comment()] }) })

    expect(await oldSave).toBe(true)
    await vi.waitFor(() => expect(store.records[TAB_ID]?.syncState).toBe('saved'))
    expect(commands.saveReviewDraft.mock.calls[1]?.[0].comments).toHaveLength(0)
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(0)
    expect(store.records[TAB_ID]?.persistedCommentIds['comment-1']).toBeUndefined()
  })

  it('keeps the persisted comment untouched while deletion is pending and the tab closes', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true } })
    let resolveDelete: (value: { status: 'ok'; data: boolean }) => void = () => {}
    commands.deleteDraftComment.mockImplementationOnce(() => new Promise((resolve) => { resolveDelete = resolve }))

    const removing = store.removeComment(TAB_ID, 'comment-1')
    const comments = store.records[TAB_ID]?.draft?.comments ?? []
    expect(comments.length).toBeGreaterThan(0)
    expect(comments.map(entry => entry.id)).toEqual(['comment-1'])
    await store.close(TAB_ID)
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    resolveDelete({ status: 'ok', data: true })
    expect(await removing).toBe(false)
  })

  it('skips the IPC call for a comment the server has never confirmed persisted', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'unsynced' })
    commands.saveReviewDraft.mockImplementation(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: { ...request, state: 'drafting' } }))

    const removed = await store.removeComment(TAB_ID, 'comment-1')

    expect(removed).toBe(true)
    expect(commands.deleteDraftComment).not.toHaveBeenCalled()
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(0)
    await store.close(TAB_ID)
    expect(commands.saveReviewDraft.mock.calls[0]?.[0].comments).toHaveLength(0)
  })

  it('does not delete a comment added after the last confirmed save, even while the tab is marked saved (NGG-232 M2)', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ comments: [comment(), comment({ id: 'comment-2' })] }),
      syncState: 'saved',
      persistedCommentIds: { 'comment-1': true },
    })

    const removed = await store.removeComment(TAB_ID, 'comment-2')

    expect(removed).toBe(true)
    expect(commands.deleteDraftComment).not.toHaveBeenCalled()
  })

  it('keeps a persisted comment and its marker when deletion returns an IPC error', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true } })
    commands.deleteDraftComment.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'gone' } })

    const removed = await store.removeComment(TAB_ID, 'comment-1')

    expect(removed).toBe(false)
    expect(store.records[TAB_ID]?.error).toBe('gone')
    const comments = store.records[TAB_ID]?.draft?.comments ?? []
    expect(comments.length).toBeGreaterThan(0)
    expect(comments.map(entry => entry.id)).toEqual(['comment-1'])
    expect(store.records[TAB_ID]?.persistedCommentIds['comment-1']).toBe(true)
    expect(store.records[TAB_ID]?.syncState).toBe('saved')
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
  })

  it('publishes a failed line comment removal once from the draft store', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true } })
    commands.deleteDraftComment.mockResolvedValue({ status: 'error', error: { code: 'storage', message: 'Deletion failed' } })
    const lineComments = useReviewLineComments({
      reviewTabId: () => TAB_ID,
      path: () => 'src/index.ts',
      baseOid: () => 'a'.repeat(40),
      headOid: () => 'b'.repeat(40),
      comments: () => [],
      prAuthor: () => 'octocat',
      localAnalysisMode: () => false,
    })

    expect(store.records[TAB_ID]?.draft?.comments.length).toBeGreaterThan(0)
    await lineComments.removeLineComment('comment-1')

    expect(commands.deleteDraftComment).toHaveBeenCalledTimes(1)
    expect(commands.deleteDraftComment).toHaveBeenCalledWith('comment-1')
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ key: `review-draft:remove-comment:${TAB_ID}`, text: 'Deletion failed', count: 1 })
  })

  it('publishes a returned false deletion once from the draft store', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true } })
    commands.deleteDraftComment.mockResolvedValue({ status: 'ok', data: false })

    expect(await store.removeComment(TAB_ID, 'comment-1')).toBe(false)
    expect(commands.deleteDraftComment).toHaveBeenCalledTimes(1)
    const retainedComments = store.records[TAB_ID]?.draft?.comments
    expect(retainedComments?.length).toBeGreaterThan(0)
    expect(retainedComments).toHaveLength(1)
    expect(store.records[TAB_ID]?.error).toBe(REVIEW_DRAFT_COPY.deleteFailed)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ key: `review-draft:remove-comment:${TAB_ID}`, text: REVIEW_DRAFT_COPY.deleteFailed, count: 1 })
  })

  it('keeps a persisted comment and its marker when deletion throws', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true } })
    commands.deleteDraftComment.mockRejectedValue(new Error('transport failure'))

    expect(await store.removeComment(TAB_ID, 'comment-1')).toBe(false)
    const comments = store.records[TAB_ID]?.draft?.comments ?? []
    expect(comments.length).toBeGreaterThan(0)
    expect(comments.map(entry => entry.id)).toEqual(['comment-1'])
    expect(store.records[TAB_ID]?.persistedCommentIds['comment-1']).toBe(true)
    expect(store.records[TAB_ID]?.syncState).toBe('saved')
  })

  it('keeps an unavailable draft comment when removal cannot reach its repository', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ comments: [comment()] }), syncState: 'unavailable', error: 'Repository folder is missing',
    })

    expect(await store.removeComment(TAB_ID, 'comment-1')).toBe(false)
    expect(store.records[TAB_ID]?.draft?.comments.length).toBeGreaterThan(0)
    expect(store.records[TAB_ID]?.draft?.comments.find(entry => entry.id === 'comment-1')).toBeDefined()
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(commands.deleteDraftComment).not.toHaveBeenCalled()
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
  })

  it('marks a repository error during comment deletion unavailable', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true },
    })
    commands.deleteDraftComment.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })

    expect(await store.removeComment(TAB_ID, 'comment-1')).toBe(false)
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.draft?.comments.length).toBeGreaterThan(0)
    expect(store.records[TAB_ID]?.persistedCommentIds['comment-1']).toBe(true)
  })

  it('applies a confirmed comment deletion after repository loss without recreating it on refresh', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ comments: [comment()] }), syncState: 'saved', persistedCommentIds: { 'comment-1': true },
    })
    let resolveDelete: (value: { status: 'ok'; data: boolean }) => void = () => {}
    commands.deleteDraftComment.mockImplementationOnce(() => new Promise((resolve) => { resolveDelete = resolve }))
    commands.saveReviewDraft.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })

    const removing = store.removeComment(TAB_ID, 'comment-1')
    expect(await store.saveDraftNow(TAB_ID)).toBe(false)
    resolveDelete({ status: 'ok', data: true })

    expect(await removing).toBe(true)
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is missing')
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(0)
    expect(store.records[TAB_ID]?.persistedCommentIds['comment-1']).toBeUndefined()

    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: {
      localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, repoPath: '/path', grantRecoveryCount: 0,
    } })
    commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ comments: [] }) })
    await store.refreshRepository(TAB_ID)
    await vi.waitFor(() => expect(store.records[TAB_ID]?.syncState).toBe('saved'))

    expect(commands.saveReviewDraft.mock.calls.at(-1)?.[0].comments).toHaveLength(0)
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(0)
  })
})

describe('useReviewDraftsStore save reconciliation (NGG-341-gated)', () => {
  it('applies a confirmed old-clone save without replacing a newer repository binding', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      localRepositoryId: 'old-repo', repoPath: '/old', pullRequestId: 'pr-1',
      draft: draft({ localRepositoryId: 'old-repo', comments: [comment()] }), syncState: 'saved',
    })
    let resolveOldSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft
      .mockImplementationOnce(() => new Promise((resolve) => { resolveOldSave = resolve }))
      .mockImplementationOnce(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: { ...request, state: 'drafting' } }))
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: {
      localRepositoryId: 'replacement-repo', repoPath: '/replacement', grantRecoveryCount: 0,
    } })
    commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })

    const oldSave = store.saveDraftNow(TAB_ID)
    await store.refreshRepository(TAB_ID)
    resolveOldSave({ status: 'ok', data: draft({ localRepositoryId: 'old-repo', body: 'server confirmed', comments: [comment()] }) })

    expect(await oldSave).toBe(false)
    await vi.waitFor(() => expect(commands.saveReviewDraft).toHaveBeenCalledTimes(2))
    expect(commands.saveReviewDraft.mock.calls[1]?.[0]).toMatchObject({
      localRepositoryId: 'replacement-repo', body: 'server confirmed',
    })
    await vi.waitFor(() => expect(store.records[TAB_ID]?.syncState).toBe('saved'))
    expect(store.records[TAB_ID]?.draft?.localRepositoryId).toBe('replacement-repo')
  })

  it('keeps repository unavailability when a pending save later succeeds', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft({ comments: [comment()] }), state: 'submitting' } })
    seedProviderRepository()
    let resolveSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })

    const saving = store.saveDraftNow(TAB_ID)
    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    resolveSave({ status: 'ok', data: draft({ body: 'confirmed summary', comments: [comment()] }) })

    expect(await saving).toBe(false)
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is missing')
    expect(store.records[TAB_ID]?.draft?.state).toBe('submitting')
    expect(store.records[TAB_ID]?.draft?.body).toBe('confirmed summary')
    expect(store.records[TAB_ID]?.persistedCommentIds['comment-1']).toBe(true)
  })

  it('treats a repository error during save as unavailable', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    commands.saveReviewDraft.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })

    expect(await store.saveDraftNow(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is missing')
    expect(store.records[TAB_ID]?.draft?.comments.length).toBeGreaterThan(0)
  })

  it('preserves a comment edited while its save is in flight and sends the edit on the next save', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment({ body: 'original text' })] }) })
    let resolveSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))

    const firstSave = store.saveDraftNow(TAB_ID)
    store.updateCommentBody(TAB_ID, 'comment-1', 'newer text')
    resolveSave({ status: 'ok', data: draft({ comments: [comment({ body: 'original text' })] }) })
    await firstSave

    expect(commands.saveReviewDraft.mock.calls[0]?.[0].comments[0].body).toBe('original text')
    expect(store.records[TAB_ID]?.draft?.comments[0]?.body).toBe('newer text')
    expect(store.records[TAB_ID]?.syncState).toBe('unsynced')

    commands.saveReviewDraft.mockResolvedValueOnce({ status: 'ok', data: draft({ comments: [comment({ body: 'newer text' })] }) })
    await store.saveDraftNow(TAB_ID)

    expect(commands.saveReviewDraft.mock.calls[1]?.[0].comments[0].body).toBe('newer text')
    expect(store.records[TAB_ID]?.draft?.comments[0]?.body).toBe('newer text')
    expect(store.records[TAB_ID]?.syncState).toBe('saved')
  })

  it('preserves draft body and verdict changed while a save is in flight', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ body: 'original summary' }) })
    let resolveSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))

    const savePromise = store.saveDraftNow(TAB_ID)
    const current = store.records[TAB_ID]?.draft
    if (current === null || current === undefined) throw new Error('missing draft')
    current.body = 'newer summary'
    current.verdict = 'approved'
    resolveSave({ status: 'ok', data: draft({ body: 'original summary' }) })
    await savePromise

    expect(store.records[TAB_ID]?.draft?.body).toBe('newer summary')
    expect(store.records[TAB_ID]?.draft?.verdict).toBe('approved')
    expect(store.records[TAB_ID]?.syncState).toBe('unsynced')
  })

  it('does not resurrect a comment deleted locally while its save was in flight (NGG-232 M3)', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    let resolveSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft.mockImplementation(() => new Promise((resolve) => { resolveSave = resolve }))

    const savePromise = store.saveDraftNow(TAB_ID)
    const record = store.records[TAB_ID]
    if (record?.draft) record.draft.comments = []
    resolveSave({ status: 'ok', data: draft({ comments: [comment()] }) })
    await savePromise

    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(0)
  })

  it('serializes saves so an older response cannot overwrite a newer edit', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    let resolveFirst: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
    const firstSave = store.saveDraftNow(TAB_ID)
    const active = store.records[TAB_ID]?.draft
    if (active === null || active === undefined) throw new Error('missing draft')
    active.body = 'newer body'
    commands.saveReviewDraft.mockImplementationOnce(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: { ...request, state: 'drafting' } }))
    const secondSave = store.saveDraftNow(TAB_ID)

    resolveFirst({ status: 'ok', data: draft({ comments: [comment({ body: 'stale' })], body: 'stale save' }) })
    await Promise.all([firstSave, secondSave])

    expect(commands.saveReviewDraft.mock.calls[1]?.[0].body).toBe('newer body')
    expect(store.records[TAB_ID]?.draft?.body).toBe('newer body')
  })
})

describe('useReviewDraftsStore reply expansion (NGG-341-gated)', () => {
  it('appends a reply as a new draft comment anchored at the same location', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ comments: [comment(), comment({ id: 'comment-2', body: 'reply body' })] }) })

    store.upsertComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), PLACEHOLDER_CONTEXT_HASH, {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10, anchorHeadOid: 'b'.repeat(40), body: 'reply body',
    })
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(2)

    await store.saveDraftNow(TAB_ID)
    expect(commands.saveReviewDraft).toHaveBeenCalledWith(expect.objectContaining({
      comments: expect.arrayContaining([expect.objectContaining({ body: 'reply body' })]),
    }))
  })
})

describe('useReviewDraftsStore submitDraft', () => {
  it('preserves the pre-submission save error for the visible submit error', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    seedProviderRepository()
    commands.saveReviewDraft.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'Draft storage is full' } })
    const confirmed = await store.submitDraft(TAB_ID, 'approved', 'looks good')
    expect(confirmed).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe('Draft storage is full')
    expect(commands.submitReviewDraft).not.toHaveBeenCalled()
  })
  it('refuses a durable draft while any session-only comment remains', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ comments: [comment()] }),
      sessionDraft: {
        baseOid: 'a'.repeat(40),
        headOid: 'b'.repeat(40),
        comments: [{
          id: 'session-comment-1', path: 'src/session.ts', side: 'new',
          lineStart: 4, lineEnd: 4, anchorHeadOid: 'b'.repeat(40),
          body: 'must not be dropped', updatedAt: 0,
        }],
      },
    })

    const confirmed = await store.submitDraft(TAB_ID, 'commented', 'summary')

    expect(confirmed).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe(REVIEW_DRAFT_COPY.sessionSubmitUnavailable)
    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(1)
    expect(store.records[TAB_ID]?.sessionDraft?.comments).toHaveLength(1)
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    expect(commands.submitReviewDraft).not.toHaveBeenCalled()
  })

  it('refuses session-only inline comments with a specific submission error', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { localRepositoryId: null, pullRequestId: null, syncState: 'unavailable' })
    store.upsertSessionComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10,
      anchorHeadOid: 'b'.repeat(40), body: 'session note',
    })

    const confirmed = await store.submitDraft(TAB_ID, 'commented', '')

    expect(confirmed).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe(REVIEW_DRAFT_COPY.sessionSubmitUnavailable)
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    expect(commands.submitReviewDraft).not.toHaveBeenCalled()
  })

  it('sets a visible submitError when the guard rejects the submission (NGG-232 C1)', async () => {
    const MOCK_RESOLUTION_ERROR = 'not found'
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { message: MOCK_RESOLUTION_ERROR } })
    const store = useReviewDraftsStore()
    await store.register(TAB_ID, context())

    const confirmed = await store.submitDraft(TAB_ID, 'approved', 'looks good')

    expect(confirmed).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe(MOCK_RESOLUTION_ERROR)
  })

  it('saves then submits the draft and clears it once the provider confirms (NGG-341-gated)', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    seedProviderRepository()
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ comments: [comment()] }) })
    commands.submitReviewDraft.mockResolvedValue({ status: 'ok', data: { confirmed: true, receiptId: 'r1', detail: 'done' } })

    const confirmed = await store.submitDraft(TAB_ID, 'approved', 'looks good')

    expect(confirmed).toBe(true)
    expect(commands.submitReviewDraft).toHaveBeenCalledWith(expect.objectContaining({ reviewDraftId: 'draft-1', number: 42 }))
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.receipt).toEqual({ confirmed: true, receiptId: 'r1', detail: 'done' })
  })

  it('marks the outcome uncertain when the submit IPC call rejects (NGG-341-gated)', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft() })
    seedProviderRepository()
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft() })
    commands.submitReviewDraft.mockRejectedValue(new Error('network down'))

    const confirmed = await store.submitDraft(TAB_ID, 'commented', '')

    expect(confirmed).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe('network down')
    expect(store.records[TAB_ID]?.receipt?.confirmed).toBe(false)
  })

  it('marks a draft unavailable when submission loses repository access', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft(), syncState: 'saved' })
    seedProviderRepository()
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft() })
    commands.submitReviewDraft.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })

    expect(await store.submitDraft(TAB_ID, 'approved', 'summary')).toBe(false)
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is missing')
    expect(store.records[TAB_ID]?.draft?.state).toBe('drafting')
  })

  it('keeps an edited draft unavailable until repository refresh resumes saving', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { repoPath: '/path', draft: draft({ comments: [comment()] }), syncState: 'saved' })
    seedProviderRepository()
    commands.saveReviewDraft.mockImplementation(async (request: SaveReviewDraftRequest) => ({
      status: 'ok', data: { ...request, state: 'drafting' },
    }))
    commands.submitReviewDraft.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })

    expect(await store.submitDraft(TAB_ID, 'approved', 'summary')).toBe(false)
    commands.saveReviewDraft.mockClear()
    store.updateCommentBody(TAB_ID, 'comment-1', 'revised note')

    expect(store.records[TAB_ID]?.draft?.comments.length).toBeGreaterThan(0)
    expect(store.records[TAB_ID]?.draft?.comments.find(entry => entry.id === 'comment-1')?.body).toBe('revised note')
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.timers[TAB_ID]).toBeUndefined()
    expect(await store.saveDraftNow(TAB_ID)).toBe(false)
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()

    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: {
      localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, repoPath: '/path', grantRecoveryCount: 0,
    } })
    commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
    await store.refreshRepository(TAB_ID)
    await vi.waitFor(() => expect(store.records[TAB_ID]?.syncState).toBe('saved'))

    expect(commands.saveReviewDraft).toHaveBeenCalledTimes(1)
    expect(commands.saveReviewDraft).toHaveBeenCalledWith(expect.objectContaining({
      comments: expect.arrayContaining([expect.objectContaining({ body: 'revised note' })]),
    }))
  })

  it('refuses to submit without clobbering state when no dashboard repository resolves (NGG-232 m7)', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft() })
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft() })

    const confirmed = await store.submitDraft(TAB_ID, 'approved', 'looks good')

    expect(confirmed).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe(REVIEW_DRAFT_COPY.unavailable)
    expect(commands.submitReviewDraft).not.toHaveBeenCalled()
  })

  it('does not clobber the in-flight submitError on a concurrent double call (NGG-232 m1)', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft(), submitting: true, submitError: 'first attempt failed' })

    const confirmed = await store.submitDraft(TAB_ID, 'approved', 'looks good')

    expect(confirmed).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe('first attempt failed')
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    expect(commands.submitReviewDraft).not.toHaveBeenCalled()
  })

  it('marks the draft unconfirmed instead of re-enabling editing when the provider does not confirm (NGG-232 M2/M3)', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft() })
    seedProviderRepository()
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft() })
    commands.submitReviewDraft.mockResolvedValue({ status: 'ok', data: { confirmed: false, receiptId: null, detail: 'pending' } })

    const confirmed = await store.submitDraft(TAB_ID, 'approved', 'looks good')

    expect(confirmed).toBe(false)
    expect(store.records[TAB_ID]?.draft?.state).toBe('unconfirmed')
    expect(store.records[TAB_ID]?.submitError).toBe(REVIEW_DRAFT_COPY.submitUncertain)
  })
})

describe('useReviewDraftsStore confirmSubmission / reopenDraft (NGG-232 M2)', () => {
  it('confirmSubmission clears the draft once the provider confirms the submission went through', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft(), state: 'unconfirmed' }, submitError: REVIEW_DRAFT_COPY.submitUncertain })
    commands.confirmReviewDraftSubmission.mockResolvedValue({ status: 'ok', data: null })

    const confirmed = await store.confirmSubmission(TAB_ID)

    expect(confirmed).toBe(true)
    expect(commands.confirmReviewDraftSubmission).toHaveBeenCalledWith('draft-1')
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.submitError).toBeNull()
  })

  it('reopenDraft returns the draft to Drafting so content can be edited again', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft(), state: 'unconfirmed' }, submitError: REVIEW_DRAFT_COPY.submitUncertain })
    commands.reopenUnconfirmedReviewDraft.mockResolvedValue({ status: 'ok', data: draft() })

    const reopened = await store.reopenDraft(TAB_ID)

    expect(reopened).toBe(true)
    expect(commands.reopenUnconfirmedReviewDraft).toHaveBeenCalledWith('draft-1')
    expect(store.records[TAB_ID]?.draft?.state).toBe('drafting')
    expect(store.records[TAB_ID]?.submitError).toBeNull()
  })
})

describe('useReviewDraftsStore partial submission and reconcileSubmission (NGG-1643)', () => {
  const lateResults = ['partial', 'returnedToDraft', 'submitted', 'refresh', 'unavailableRefresh'] as const
  const confirmedMutations = ['save', 'delete', 'discard'] as const
  const lateResultCases = lateResults.flatMap(lateResult => confirmedMutations.map(mutation => ({ lateResult, mutation })))

  it('covers every late result and confirmed mutation pair', () => {
    expect(lateResultCases.length).toBe(15)
    expect(new Set(lateResultCases.map(({ lateResult, mutation }) => `${lateResult}:${mutation}`)).size).toBe(lateResultCases.length)
  })

  it.each(lateResultCases)('classifies a late $lateResult result after a confirmed $mutation', async ({ lateResult, mutation }) => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      repoPath: '/path', draft: draft({ state: 'submitting', comments: [comment()] }),
      syncState: 'saved', persistedCommentIds: { 'comment-1': true },
    })
    seedProviderRepository()
    let resolveRepository: (value: { status: 'ok'; data: { localRepositoryId: string; repoPath: string; grantRecoveryCount: number } }
      | { status: 'error'; error: { code: string; message: string } }) => void = () => {}
    let resolveCheck: (value: { status: 'ok'; data: { status: string; posted: number; expected: number; detail: string } }) => void = () => {}
    if (lateResult === 'refresh' || lateResult === 'unavailableRefresh') {
      commands.resolveReviewTabRepository.mockImplementationOnce(() => new Promise((resolve) => { resolveRepository = resolve }))
      commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
    } else {
      commands.reconcileReviewDraftSubmission.mockImplementationOnce(() => new Promise((resolve) => { resolveCheck = resolve }))
    }
    const isRefresh = lateResult === 'refresh' || lateResult === 'unavailableRefresh'
    const lateRequest = isRefresh ? store.refreshRepository(TAB_ID) : store.reconcileSubmission(TAB_ID)

    if (mutation === 'save') {
      commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ state: 'submitting', comments: [comment()] }) })
      expect(await store.saveDraftNow(TAB_ID)).toBe(true)
    } else if (mutation === 'delete') {
      commands.deleteDraftComment.mockResolvedValue({ status: 'ok', data: true })
      commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ state: 'submitting', comments: [] }) })
      expect(await store.removeComment(TAB_ID, 'comment-1')).toBe(true)
      await vi.waitFor(() => expect(store.records[TAB_ID]?.syncState).toBe('saved'))
    } else {
      commands.discardReviewDraft.mockResolvedValue({ status: 'ok', data: null })
      expect(await store.discardDraft(TAB_ID)).toBe(true)
    }

    const record = store.records[TAB_ID]!
    const confirmedDraft = JSON.stringify(record.draft)
    const confirmedSyncState = record.syncState
    const confirmedCommentPersisted = record.persistedCommentIds['comment-1']
    const confirmedGeneration = record.draftGeneration
    const confirmedRepositoryId = record.localRepositoryId
    const confirmedRepoPath = record.repoPath
    if (lateResult === 'refresh') {
      resolveRepository({ status: 'ok', data: {
        localRepositoryId: 'replacement-repo', repoPath: '/replacement', grantRecoveryCount: 0,
      } })
    } else if (lateResult === 'unavailableRefresh') {
      resolveRepository({ status: 'error', error: { code: 'not_found', message: 'Repository was removed' } })
    } else {
      resolveCheck({ status: 'ok', data: {
        status: lateResult, posted: lateResult === 'partial' ? 1 : 0, expected: 2, detail: lateResult,
      } })
    }
    const submitted = lateResult === 'submitted' && mutation !== 'discard'
    expect(await lateRequest).toBe(isRefresh ? undefined : submitted)

    if (submitted) {
      expect(record.draft).toBeNull()
      expect(record.syncState).toBe('unsynced')
      expect(record.persistedCommentIds['comment-1']).toBeUndefined()
      expect(record.draftGeneration).toBe(confirmedGeneration + 1)
    } else if (lateResult === 'unavailableRefresh') {
      expect(JSON.stringify(record.draft)).toBe(confirmedDraft)
      expect(record.syncState).toBe('unavailable')
      expect(record.error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
      expect(record.persistedCommentIds['comment-1']).toBe(confirmedCommentPersisted)
      expect(record.draftGeneration).toBe(confirmedGeneration + 1)
    } else {
      expect(JSON.stringify(record.draft)).toBe(confirmedDraft)
      expect(record.syncState).toBe(confirmedSyncState)
      expect(record.persistedCommentIds['comment-1']).toBe(confirmedCommentPersisted)
      expect(record.draftGeneration).toBe(confirmedGeneration)
    }
    expect(record.localRepositoryId).toBe(lateResult === 'unavailableRefresh' ? null : confirmedRepositoryId)
    expect(record.repoPath).toBe(lateResult === 'unavailableRefresh' ? null : confirmedRepoPath)
    expect(record.submitError).toBeNull()
  })

  it('clears a submitted draft after a repository relink during the provider check', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      repoPath: '/path', draft: draft({ state: 'submitting', comments: [comment()] }),
      syncState: 'saved', persistedCommentIds: { 'comment-1': true },
    })
    seedProviderRepository()
    let resolveCheck: (value: { status: 'ok'; data: { status: string; posted: number; expected: number; detail: string } }) => void = () => {}
    commands.reconcileReviewDraftSubmission.mockImplementationOnce(() => new Promise((resolve) => { resolveCheck = resolve }))
    const checking = store.reconcileSubmission(TAB_ID)
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: {
      localRepositoryId: 'replacement-repo', repoPath: '/replacement', grantRecoveryCount: 0,
    } })
    commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
    commands.saveReviewDraft.mockImplementation(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: {
      ...request, state: 'submitting',
    } }))

    await store.refreshRepository(TAB_ID)
    await vi.waitFor(() => expect(store.records[TAB_ID]?.syncState).toBe('saved'))
    expect(Object.keys(store.records[TAB_ID]!.persistedCommentIds)).toHaveLength(1)
    resolveCheck({ status: 'ok', data: { status: 'submitted', posted: 1, expected: 1, detail: 'submitted' } })

    expect(await checking).toBe(true)
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.localRepositoryId).toBe('replacement-repo')
    expect(store.records[TAB_ID]?.repoPath).toBe('/replacement')
    expect(store.records[TAB_ID]?.persistedCommentIds).toEqual({})
    expect(store.records[TAB_ID]?.syncState).toBe('unsynced')
    expect(store.records[TAB_ID]?.submitError).toBeNull()
  })

  it('keeps repository access unavailable after a provider check confirms submission', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ state: 'unconfirmed' }), syncState: 'unavailable', error: 'Repository was removed',
    })
    seedProviderRepository()
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'ok', data: {
      status: 'submitted', posted: 1, expected: 1, detail: 'submitted',
    } })

    expect(await store.reconcileSubmission(TAB_ID)).toBe(true)
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository was removed')
  })

  it.each(['reopen', 'confirm', 'submit'] as const)('does not apply a late %s response after discard', async (operation) => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ state: 'unconfirmed', comments: [comment()] }),
      syncState: 'saved', persistedCommentIds: { 'comment-1': true },
    })
    seedProviderRepository()
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ state: 'unconfirmed', comments: [comment()] }) })
    let resolveLate: (value: unknown) => void = () => {}
    if (operation === 'reopen') {
      commands.reopenUnconfirmedReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveLate = resolve }))
    } else if (operation === 'confirm') {
      commands.confirmReviewDraftSubmission.mockImplementationOnce(() => new Promise((resolve) => { resolveLate = resolve }))
    } else {
      commands.submitReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveLate = resolve }))
    }
    const lateRequest = operation === 'reopen' ? store.reopenDraft(TAB_ID)
      : operation === 'confirm' ? store.confirmSubmission(TAB_ID)
        : store.submitDraft(TAB_ID, 'approved', '')
    if (operation === 'submit') await vi.waitFor(() => expect(commands.submitReviewDraft).toHaveBeenCalledTimes(1))
    commands.discardReviewDraft.mockResolvedValue({ status: 'ok', data: null })

    expect(await store.discardDraft(TAB_ID)).toBe(true)
    if (operation === 'reopen') resolveLate({ status: 'ok', data: draft() })
    else if (operation === 'confirm') resolveLate({ status: 'ok', data: null })
    else resolveLate({ status: 'ok', data: { confirmed: true, receiptId: 'receipt-1', detail: 'submitted' } })

    expect(await lateRequest).toBe(false)
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.receipt).toBeNull()
    expect(store.records[TAB_ID]?.persistedCommentIds['comment-1']).toBeUndefined()
  })

  it('keeps a newer confirmed save when an older reopen succeeds', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ state: 'unconfirmed' }), syncState: 'saved' })
    let resolveReopen: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.reopenUnconfirmedReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveReopen = resolve }))
    const reopening = store.reopenDraft(TAB_ID)
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ state: 'unconfirmed', body: 'newer confirmed summary' }) })

    expect(await store.saveDraftNow(TAB_ID)).toBe(true)
    resolveReopen({ status: 'ok', data: draft({ state: 'drafting' }) })

    expect(await reopening).toBe(true)
    expect(store.records[TAB_ID]?.draft?.state).toBe('drafting')
    expect(store.records[TAB_ID]?.draft?.body).toBe('newer confirmed summary')
  })

  it('does not surface a rejected provider check after discard', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ state: 'submitting' }), syncState: 'saved' })
    seedProviderRepository()
    let rejectCheck: (reason: Error) => void = () => {}
    commands.reconcileReviewDraftSubmission.mockImplementationOnce(() => new Promise((resolve, reject) => { rejectCheck = reject }))
    const checking = store.reconcileSubmission(TAB_ID)
    commands.discardReviewDraft.mockResolvedValue({ status: 'ok', data: null })

    expect(await store.discardDraft(TAB_ID)).toBe(true)
    rejectCheck(new Error('old provider check failed'))

    expect(await checking).toBe(false)
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.submitError).toBeNull()
  })

  it('moves an interrupted draft to unconfirmed after a partial provider check and clears stale errors', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: { ...draft(), state: 'submitting' }, error: 'Repository is unavailable',
    })
    seedProviderRepository()
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'ok', data: {
      status: 'partial', posted: 1, expected: 2, detail: 'partial',
    } })

    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.draft?.state).toBe('unconfirmed')
    expect(store.records[TAB_ID]?.error).toBeNull()
    expect(store.records[TAB_ID]?.submitError).toBe(REVIEW_DRAFT_COPY.reconcilePartial(1, 2))
  })

  type Outcome = { status: string, posted: number, expected: number, detail: string }

  function outcome(status: string, posted: number, expected: number): { status: 'ok', data: Outcome } {
    return { status: 'ok', data: { status, posted, expected, detail: status } }
  }

  function seedUnconfirmed(): ReturnType<typeof useReviewDraftsStore> {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft(), state: 'unconfirmed' }, submitError: REVIEW_DRAFT_COPY.submitPartial })
    seedProviderRepository()
    return store
  }

  it('keeps the draft unconfirmed with the partial copy when the backend reports a partial submit', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    seedProviderRepository()
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ comments: [comment()] }) })
    commands.submitReviewDraft.mockResolvedValue({ status: 'error', error: { code: 'review_partially_submitted', message: 'partial' } })

    expect(await store.submitDraft(TAB_ID, 'approved', '')).toBe(false)
    expect(store.records[TAB_ID]?.draft?.state).toBe('unconfirmed')
    expect(store.records[TAB_ID]?.submitError).toBe(REVIEW_DRAFT_COPY.submitPartial)
  })

  it('clears the draft when the provider holds the whole review', async () => {
    const store = seedUnconfirmed()
    commands.reconcileReviewDraftSubmission.mockResolvedValue(outcome('submitted', 2, 2))

    expect(await store.reconcileSubmission(TAB_ID)).toBe(true)
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.submitError).toBeNull()
  })

  it('returns the draft to drafting when the provider holds nothing', async () => {
    const store = seedUnconfirmed()
    commands.reconcileReviewDraftSubmission.mockResolvedValue(outcome('returnedToDraft', 0, 2))

    expect(await store.reconcileSubmission(TAB_ID)).toBe(true)
    expect(store.records[TAB_ID]?.draft?.state).toBe('drafting')
    expect(store.records[TAB_ID]?.submitError).toBeNull()
  })

  it('stays unconfirmed with a specific message for each unresolved outcome', async () => {
    const unresolved: Array<[Outcome['status'], number, string]> = [
      ['partial', 1, REVIEW_DRAFT_COPY.reconcilePartial(1, 2)],
      ['staged', 0, REVIEW_DRAFT_COPY.reconcileStaged],
      ['undetermined', 0, REVIEW_DRAFT_COPY.reconcileUndetermined],
    ]
    expect(new Set(unresolved.map(([, , message]) => message)).size).toBe(unresolved.length)
    for (const [status, posted, message] of unresolved) {
      const store = seedUnconfirmed()
      commands.reconcileReviewDraftSubmission.mockResolvedValue(outcome(status, posted, 2))

      expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
      expect(store.records[TAB_ID]?.draft?.state).toBe('unconfirmed')
      expect(store.records[TAB_ID]?.submitError).toBe(message)
    }
  })

  it('surfaces a command error and a rejected call without changing the draft', async () => {
    const store = seedUnconfirmed()
    commands.reconcileReviewDraftSubmission.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'provider down' } })
    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe('provider down')

    commands.reconcileReviewDraftSubmission.mockRejectedValueOnce(new Error('ipc closed'))
    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe('ipc closed')
    expect(store.records[TAB_ID]?.draft?.state).toBe('unconfirmed')
  })

  it('marks an interrupted draft unavailable when its repository vanishes during recovery', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft(), state: 'submitting' }, syncState: 'saved' })
    seedProviderRepository()
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository was removed',
    } })

    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository was removed')
    expect(store.records[TAB_ID]?.submitError).toBeNull()
    expect(store.records[TAB_ID]?.draft?.state).toBe('submitting')
  })

  it('clears a recovery unavailable state when repository access returns with the same binding', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      localRepositoryId: 'repo-id', repoPath: '/path', pullRequestId: 'pull-request-42',
      draft: { ...draft(), state: 'submitting' }, syncState: 'unavailable', error: 'Repository was removed',
    })
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: {
      localRepositoryId: 'repo-id', repoPath: '/path', grantRecoveryCount: 0,
    } })

    await store.refreshRepository(TAB_ID)

    expect(store.records[TAB_ID]?.syncState).toBe('unsynced')
    expect(store.records[TAB_ID]?.error).toBeNull()
    expect(store.records[TAB_ID]?.draft?.state).toBe('submitting')
  })

  it('refuses to reconcile without a resolvable provider repository', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft(), state: 'unconfirmed' } })

    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.submitError).toBe(REVIEW_DRAFT_COPY.unavailable)
    expect(commands.reconcileReviewDraftSubmission).not.toHaveBeenCalled()
  })
})

describe('useReviewDraftsStore discardDraft (NGG-341-gated)', () => {
  it('refuses to discard while repository access is unavailable', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft(), syncState: 'unavailable', error: 'Repository folder is missing',
    })

    expect(await store.discardDraft(TAB_ID)).toBe(false)
    expect(commands.discardReviewDraft).not.toHaveBeenCalled()
    expect(store.records[TAB_ID]?.draft?.id).toBe('draft-1')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is missing')
  })

  it('clears a confirmed discard after repository loss without reviving it on refresh', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft(), state: 'submitting' }, syncState: 'saved' })
    seedProviderRepository()
    let resolveDiscard: (value: { status: 'ok'; data: null }) => void = () => {}
    commands.discardReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveDiscard = resolve }))
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_found', message: 'Repository folder is missing',
    } })

    const discarding = store.discardDraft(TAB_ID)
    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    resolveDiscard({ status: 'ok', data: null })

    expect(await discarding).toBe(true)
    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is missing')

    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: {
      localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, repoPath: '/path', grantRecoveryCount: 0,
    } })
    commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
    await store.refreshRepository(TAB_ID)

    expect(store.records[TAB_ID]?.draft).toBeNull()
    expect(store.records[TAB_ID]?.syncState).toBe('unsynced')
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
  })

  it('preserves repository unavailability when an in-flight discard rejects', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft(), state: 'submitting' }, syncState: 'saved' })
    seedProviderRepository()
    let rejectDiscard: (reason: Error) => void = () => {}
    commands.discardReviewDraft.mockImplementationOnce(() => new Promise((resolve, reject) => { rejectDiscard = reject }))
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_found', message: 'Repository folder is missing',
    } })

    const discarding = store.discardDraft(TAB_ID)
    expect(await store.reconcileSubmission(TAB_ID)).toBe(false)
    rejectDiscard(new Error('IPC failed'))

    expect(await discarding).toBe(false)
    expect(store.records[TAB_ID]?.draft?.id).toBe('draft-1')
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
    expect(store.records[TAB_ID]?.error).toBe('Repository folder is missing')
  })

  it('does not clear a replacement draft when an older discard succeeds', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft(), syncState: 'saved' })
    let resolveDiscard: (value: { status: 'ok'; data: null }) => void = () => {}
    commands.discardReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveDiscard = resolve }))

    const discarding = store.discardDraft(TAB_ID)
    store.records[TAB_ID]!.draft = draft({ id: 'new-draft' })
    resolveDiscard({ status: 'ok', data: null })

    expect(await discarding).toBe(false)
    expect(store.records[TAB_ID]?.draft?.id).toBe('new-draft')
  })

  it('does not discard after a pending save loses repository access', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft(), syncState: 'unsynced' })
    let resolveSave: (value: { status: 'error'; error: { code: string; message: string } }) => void = () => {}
    commands.saveReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))

    const saving = store.saveDraftNow(TAB_ID)
    const discarding = store.discardDraft(TAB_ID)
    resolveSave({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })

    expect(await saving).toBe(false)
    expect(await discarding).toBe(false)
    expect(commands.discardReviewDraft).not.toHaveBeenCalled()
    expect(store.records[TAB_ID]?.draft?.id).toBe('draft-1')
    expect(store.records[TAB_ID]?.syncState).toBe('unavailable')
  })

  it('marks a stranded draft unauthorized when discard loses repository access', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: { ...draft(), state: 'submitting' }, syncState: 'saved' })
    commands.discardReviewDraft.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository permission expired',
    } })

    expect(await store.discardDraft(TAB_ID)).toBe(false)
    expect(store.records[TAB_ID]?.syncState).toBe('authorization')
    expect(store.records[TAB_ID]?.error).toBe('Repository permission expired')
    expect(store.records[TAB_ID]?.draft?.state).toBe('submitting')
  })

  it('discards the draft via IPC and resets sync state', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'saved' })
    commands.discardReviewDraft.mockResolvedValue({ status: 'ok', data: null })

    const discarded = await store.discardDraft(TAB_ID)

    expect(discarded).toBe(true)
    expect(commands.discardReviewDraft).toHaveBeenCalledWith('draft-1')
    expect(store.records[TAB_ID]?.draft).toBeNull()
  })

  it('waits for an in-flight save before discarding its draft', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    let resolveSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))
    commands.discardReviewDraft.mockResolvedValue({ status: 'ok', data: null })

    const saving = store.saveDraftNow(TAB_ID)
    const discarding = store.discardDraft(TAB_ID)

    expect(commands.discardReviewDraft).not.toHaveBeenCalled()
    resolveSave({ status: 'ok', data: draft({ comments: [comment()] }) })
    await Promise.all([saving, discarding])

    expect(commands.discardReviewDraft).toHaveBeenCalledWith('draft-1')
    expect(store.records[TAB_ID]?.draft).toBeNull()
  })
})

describe('useReviewDraftsStore saveDraftNow payload shape (NGG-232 C2)', () => {
  it('sends exactly the SaveReviewDraftRequest fields, never the ReviewDraftDto state field', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: draft({ comments: [comment()] }) })

    await store.saveDraftNow(TAB_ID)

    expect(commands.saveReviewDraft).toHaveBeenCalledTimes(1)
    const payload = commands.saveReviewDraft.mock.calls[0]?.[0] as Record<string, unknown>
    expect(Object.keys(payload).sort()).toEqual([
      'baseOid', 'body', 'comments', 'headOid', 'id', 'localRepositoryId',
      'pullRequestId', 'updatedAt', 'verdict', 'worktreeId',
    ].sort())
    expect(payload).not.toHaveProperty('state')
  })
})

describe('useReviewDraftsStore close (NGG-232 M4)', () => {
  it('flushes the replacement clone edit when relink invalidates an in-flight save', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      localRepositoryId: 'old-repo',
      repoPath: '/old',
      pullRequestId: 'pull-request-42',
      draft: draft({ localRepositoryId: 'old-repo', pullRequestId: 'pull-request-42', comments: [comment({ body: 'edited text' })] }),
    })
    let rejectOldSave: (value: { status: 'error'; error: { code: string; message: string } }) => void = () => {}
    let rejectReplacementSave: (value: { status: 'error'; error: { code: string; message: string } }) => void = () => {}
    let resolveCloseSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft
      .mockImplementationOnce(() => new Promise((resolve) => { rejectOldSave = resolve }))
      .mockImplementationOnce(() => new Promise((resolve) => { rejectReplacementSave = resolve }))
      .mockImplementationOnce(() => new Promise((resolve) => { resolveCloseSave = resolve }))
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'replacement-repo', repoPath: '/replacement' } })

    const oldSave = store.saveDraftNow(TAB_ID)
    await store.refreshRepository(TAB_ID)
    expect(commands.saveReviewDraft).toHaveBeenCalledTimes(1)

    let closed = false
    const closing = store.close(TAB_ID).then(() => { closed = true })
    await Promise.resolve()
    expect(closed).toBe(false)
    rejectOldSave({ status: 'error', error: { code: 'validation', message: 'old clone rejected' } })
    await oldSave
    await vi.waitFor(() => expect(commands.saveReviewDraft).toHaveBeenCalledTimes(2))
    rejectReplacementSave({ status: 'error', error: { code: 'validation', message: 'replacement save rejected' } })
    await vi.waitFor(() => expect(commands.saveReviewDraft).toHaveBeenCalledTimes(3))
    expect(closed).toBe(false)
    expect(commands.saveReviewDraft).toHaveBeenCalledTimes(3)
    expect(commands.saveReviewDraft.mock.calls[2]?.[0]).toMatchObject({
      localRepositoryId: 'replacement-repo',
      comments: [expect.objectContaining({ body: 'edited text' })],
    })
    resolveCloseSave({ status: 'ok', data: draft({ localRepositoryId: 'replacement-repo', pullRequestId: 'pull-request-42', comments: [comment({ body: 'edited text' })] }) })
    await closing

    expect(store.records[TAB_ID]).toBeUndefined()
  })

  it('flushes a pending debounced save before dropping the record (NGG-341-gated)', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { syncState: 'saved', draft: draft({ comments: [comment()] }) })
    commands.saveReviewDraft.mockImplementation(async (request: SaveReviewDraftRequest) => ({ status: 'ok', data: { ...request, state: 'drafting' } }))

    store.upsertComment(TAB_ID, 'a'.repeat(40), 'b'.repeat(40), PLACEHOLDER_CONTEXT_HASH, {
      path: 'src/index.ts', side: 'new', lineStart: 10, lineEnd: 10, anchorHeadOid: 'b'.repeat(40), body: 'left a note',
    })
    await store.close(TAB_ID)

    expect(commands.saveReviewDraft).toHaveBeenCalledTimes(1)
    expect(commands.saveReviewDraft.mock.calls[0]?.[0].comments).toHaveLength(2)
    expect(store.records[TAB_ID]).toBeUndefined()
  })

  it('keeps the draft record when closing cannot save it', async () => {
    const store = useReviewDraftsStore()
    const localDraft = draft({ comments: [comment()] })
    seedAvailableRecord(store, { draft: localDraft, syncState: 'unsynced' })
    commands.saveReviewDraft.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'save failed' } })

    await store.close(TAB_ID)

    expect(store.records[TAB_ID]?.draft).toEqual(localDraft)
    expect(store.records[TAB_ID]?.syncState).toBe('error')
  })

  it('keeps edits made while a closing save is in flight', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'unsynced' })
    let resolveSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))

    const closing = store.close(TAB_ID)
    store.records[TAB_ID]!.draft!.comments[0]!.body = 'edit after save began'
    resolveSave({ status: 'ok', data: draft({ comments: [comment()] }) })
    await closing

    expect(store.records[TAB_ID]?.draft?.comments[0]?.body).toBe('edit after save began')
    expect(store.records[TAB_ID]?.syncState).toBe('unsynced')
  })

  it('keeps an unsynced draft when its repository binding is unavailable', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, {
      draft: draft({ comments: [comment()] }),
      localRepositoryId: null,
      syncState: 'unavailable',
    })

    await store.close(TAB_ID)

    expect(store.records[TAB_ID]?.draft?.comments).toHaveLength(1)
    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
  })

  it('keeps the review tab open after a failed closing save and closes it after a retry', async () => {
    const workspace = useWorkspaceStore()
    const store = useReviewDraftsStore()
    const id = workspace.openReviewTab(context(), 'Review')
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }), syncState: 'unsynced' }, id)
    commands.saveReviewDraft.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'save failed' } })

    expect(workspace.closeTab(id)).toBe(id)
    await vi.waitFor(() => expect(store.records[id]?.syncState).toBe('error'))
    expect(workspace.tabs.map(tab => tab.id)).toContain(id)

    commands.saveReviewDraft.mockResolvedValueOnce({ status: 'ok', data: draft({ comments: [comment()] }) })
    workspace.closeTab(id)

    await vi.waitFor(() => expect(workspace.tabs.map(tab => tab.id)).not.toContain(id))
  })

  it('does not discard a replacement tab while an older close waits for its save', async () => {
    const store = useReviewDraftsStore()
    seedAvailableRecord(store, { draft: draft({ comments: [comment()] }) })
    let resolveSave: (value: { status: 'ok'; data: ReviewDraftDto }) => void = () => {}
    commands.saveReviewDraft.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))

    const closing = store.close(TAB_ID)
    const replacement = { ...store.records[TAB_ID]!, draft: null, syncState: 'unavailable' as const }
    store.records[TAB_ID] = replacement
    const storedReplacement = store.records[TAB_ID]!
    resolveSave({ status: 'ok', data: draft({ comments: [comment()] }) })
    await closing

    expect(store.records[TAB_ID]).toBe(storedReplacement)
  })

  it('drops the record immediately when there is no pending save', async () => {
    const store = useReviewDraftsStore()
    await store.register(TAB_ID, context())

    await store.close(TAB_ID)

    expect(commands.saveReviewDraft).not.toHaveBeenCalled()
    expect(store.records[TAB_ID]).toBeUndefined()
  })

  describe('register', () => {
    it('sets unsynced and localRepositoryId when resolved', async () => {
      commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path' } })
      const store = useReviewDraftsStore()
      await store.register(TAB_ID, context())
      const record = store.records[TAB_ID]
      expect(record?.localRepositoryId).toBe('repo-id')
      expect(record?.repoPath).toBe('/path')
      expect(record?.syncState).toBe('unsynced')
      expect(record?.error).toBeNull()
    })

    it('sets unavailable and assigns resolution error when resolution fails', async () => {
      commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { message: 'not found' } })
      const store = useReviewDraftsStore()
      await store.register(TAB_ID, context())
      const record = store.records[TAB_ID]
      expect(record?.localRepositoryId).toBeNull()
      expect(record?.syncState).toBe('unavailable')
      expect(record?.error).toBe('not found')
    })
  })
})
