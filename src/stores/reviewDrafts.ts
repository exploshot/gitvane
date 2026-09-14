import { defineStore } from 'pinia'

import { REVIEW_DRAFT_COPY, REVIEW_DRAFT_SAVE_DELAY_MS } from '@/constants/reviewDrafts'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { commands } from '@/types/generated/bindings'
import type {
  DiffSide,
  DraftCommentDto,
  ProviderRepository,
  ReviewDraftDto,
  ReviewDraftVerdictDto,
  SubmitReviewDraftReceipt,
  WorkspaceReview,
} from '@/types/generated/bindings'

export type ReviewDraftSyncState = 'unavailable' | 'unsynced' | 'saving' | 'saved' | 'error'

export interface NewDraftCommentInput {
  path: string
  side: DiffSide
  lineStart: number
  lineEnd: number
  contextHash: string
  anchorHeadOid: string
  body: string
}

export interface ReviewDraftTabState {
  context: WorkspaceReview
  localRepositoryId: string | null
  pullRequestId: string | null
  draft: ReviewDraftDto | null
  syncState: ReviewDraftSyncState
  error: string | null
  submitting: boolean
  submitError: string | null
  receipt: SubmitReviewDraftReceipt | null
  persistedCommentIds: Record<string, boolean>
  saveGeneration: number
}

function generateRecordId(): string {
  return crypto.randomUUID().replace(/-/g, '')
}

function message(error: unknown): string {
  return error instanceof Error ? error.message : REVIEW_DRAFT_COPY.saveFailed
}

function repositoryFrom(context: WorkspaceReview): ProviderRepository {
  return { connectionId: context.connectionId, remoteId: context.remoteId, fullPath: context.fullPath, webUrl: '', canWrite: false }
}

// see NGG-341: no IPC resolves a WorkspaceReview to a local repository id yet
function resolveLocalRepositoryId(_context: WorkspaceReview): string | null {
  return null
}

function resolvePullRequestId(context: WorkspaceReview): string | null {
  const dashboard = usePullRequestDashboardStore()
  const repository = dashboard.repository
  if (repository === null || repository.connectionId !== context.connectionId || repository.remoteId !== context.remoteId) return null
  return dashboard.items.find((item) => item.number === context.number)?.id ?? null
}

// see NGG-232 M3: keep comments the user added since the last save and drop
// comments they deleted meanwhile, instead of overwriting local with server.
function reconcileDraft(local: ReviewDraftDto, server: ReviewDraftDto): ReviewDraftDto {
  const localIds = new Set(local.comments.map((comment) => comment.id))
  const serverIds = new Set(server.comments.map((comment) => comment.id))
  const kept = server.comments.filter((comment) => localIds.has(comment.id))
  const added = local.comments.filter((comment) => !serverIds.has(comment.id))
  return { ...server, comments: [...kept, ...added] }
}

export const useReviewDraftsStore = defineStore('reviewDrafts', {
  state: () => ({
    records: {} as Record<string, ReviewDraftTabState>,
    timers: {} as Record<string, ReturnType<typeof setTimeout> | undefined>,
  }),
  actions: {
    register(id: string, context: WorkspaceReview): void {
      const localRepositoryId = resolveLocalRepositoryId(context)
      this.records[id] = {
        context: { ...context },
        localRepositoryId,
        pullRequestId: resolvePullRequestId(context),
        draft: null,
        syncState: localRepositoryId === null ? 'unavailable' : 'unsynced',
        error: localRepositoryId === null ? REVIEW_DRAFT_COPY.unavailable : null,
        submitting: false,
        submitError: null,
        receipt: null,
        persistedCommentIds: {},
        saveGeneration: 0,
      }
    },
    async close(id: string): Promise<void> {
      const timer = this.timers[id]
      if (timer !== undefined) {
        clearTimeout(timer)
        delete this.timers[id]
        await this.saveDraftNow(id)
      }
      delete this.records[id]
    },
    ensureDraft(id: string, baseOid: string, headOid: string): ReviewDraftDto | null {
      const record = this.records[id]
      if (record === undefined || record.localRepositoryId === null || record.pullRequestId === null) return null
      if (record.draft !== null) return record.draft
      record.draft = {
        id: generateRecordId(),
        pullRequestId: record.pullRequestId,
        localRepositoryId: record.localRepositoryId,
        worktreeId: null,
        baseOid,
        headOid,
        state: 'drafting',
        verdict: 'pending',
        body: '',
        updatedAt: Math.floor(Date.now() / 1000),
        comments: [],
      }
      return record.draft
    },
    pendingCount(id: string): number {
      return this.records[id]?.draft?.comments.length ?? 0
    },
    scheduleSave(id: string): void {
      const timer = this.timers[id]
      if (timer !== undefined) clearTimeout(timer)
      this.timers[id] = setTimeout(() => { void this.saveDraftNow(id) }, REVIEW_DRAFT_SAVE_DELAY_MS)
    },
    upsertComment(id: string, baseOid: string, headOid: string, input: NewDraftCommentInput): DraftCommentDto | null {
      const draft = this.ensureDraft(id, baseOid, headOid)
      if (draft === null) return null
      const comment: DraftCommentDto = {
        id: generateRecordId(),
        reviewDraftId: draft.id,
        path: input.path,
        side: input.side,
        lineStart: input.lineStart,
        lineEnd: input.lineEnd,
        contextHash: input.contextHash,
        body: input.body,
        anchorHeadOid: input.anchorHeadOid,
        anchorState: 'fresh',
        updatedAt: Math.floor(Date.now() / 1000),
      }
      draft.comments = [...draft.comments, comment]
      this.scheduleSave(id)
      return comment
    },
    updateCommentBody(id: string, commentId: string, body: string): void {
      const draft = this.records[id]?.draft
      if (draft === null || draft === undefined) return
      const comment = draft.comments.find((entry) => entry.id === commentId)
      if (comment === undefined) return
      comment.body = body
      comment.updatedAt = Math.floor(Date.now() / 1000)
      this.scheduleSave(id)
    },
    async removeComment(id: string, commentId: string): Promise<boolean> {
      const record = this.records[id]
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null) return false
      const wasPersisted = record.persistedCommentIds[commentId] === true
      draft.comments = draft.comments.filter((comment) => comment.id !== commentId)
      delete record.persistedCommentIds[commentId]
      if (!wasPersisted) return true
      try {
        const result = await commands.deleteDraftComment(commentId)
        if (result.status === 'error') { record.error = result.error.message; return false }
        void this.saveDraftNow(id)
        return result.data
      } catch (error) { record.error = message(error); return false }
    },
    async saveDraftNow(id: string): Promise<boolean> {
      const timer = this.timers[id]
      if (timer !== undefined) { clearTimeout(timer); delete this.timers[id] }
      const record = this.records[id]
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null) return false
      if (record.localRepositoryId === null) { record.syncState = 'unavailable'; record.error = REVIEW_DRAFT_COPY.unavailable; return false }
      record.syncState = 'saving'
      const generation = ++record.saveGeneration
      try {
        const result = await commands.saveReviewDraft(draft)
        if (record.saveGeneration !== generation) return true
        if (result.status === 'error') { record.syncState = 'error'; record.error = result.error.message; return false }
        record.draft = reconcileDraft(draft, result.data)
        for (const comment of result.data.comments) record.persistedCommentIds[comment.id] = true
        record.syncState = 'saved'
        record.error = null
        return true
      } catch (error) {
        if (record.saveGeneration !== generation) return true
        record.syncState = 'error'
        record.error = message(error)
        return false
      }
    },
    async discardDraft(id: string): Promise<boolean> {
      const record = this.records[id]
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null) return false
      try {
        const result = await commands.discardReviewDraft(draft.id)
        if (result.status === 'error') { record.error = result.error.message; return false }
        record.draft = null
        record.syncState = record.localRepositoryId === null ? 'unavailable' : 'unsynced'
        return true
      } catch (error) { record.error = message(error); return false }
    },
    async submitDraft(id: string, verdict: ReviewDraftVerdictDto, body: string): Promise<boolean> {
      const record = this.records[id]
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null || record.submitting) {
        if (record !== undefined) record.submitError = record.error ?? REVIEW_DRAFT_COPY.unavailable
        return false
      }
      record.submitting = true
      record.submitError = null
      draft.verdict = verdict
      draft.body = body
      try {
        const saved = await this.saveDraftNow(id)
        if (!saved) { record.submitError = REVIEW_DRAFT_COPY.saveFailed; return false }
        const result = await commands.submitReviewDraft({
          reviewDraftId: draft.id,
          repository: repositoryFrom(record.context),
          number: record.context.number,
        })
        if (result.status === 'error') { record.submitError = result.error.message; return false }
        record.receipt = result.data
        if (result.data.confirmed) { record.draft = null; record.syncState = record.localRepositoryId === null ? 'unavailable' : 'unsynced' }
        return result.data.confirmed
      } catch (error) {
        record.submitError = message(error)
        record.receipt = { confirmed: false, receiptId: null, detail: REVIEW_DRAFT_COPY.submitUncertain }
        return false
      } finally { record.submitting = false }
    },
  },
})
