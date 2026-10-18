import { defineStore } from 'pinia'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { REVIEW_REPOSITORY_AUTHORIZATION, REVIEW_REPOSITORY_NOT_FOUND, REVIEW_REPOSITORY_NOT_IN_SESSION, REVIEW_REPOSITORY_PATH_UNAVAILABLE, REVIEW_REPOSITORY_UNAVAILABLE, reviewRepositoryUnavailableMessageKey } from '@/constants/reviewRepository'
import { REPOSITORY_SESSION_ERROR_CODE, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'

import { errorMessage } from '@/utils/ipcError'
import { MAX_REVIEW_COMPOSER_BODIES_PER_PR, MAX_REVIEW_SUMMARY_BYTES, REVIEW_DRAFT_COPY, REVIEW_DRAFT_SAVE_DELAY_MS } from '@/constants/reviewDrafts'
import { PROVIDER_COPY } from '@/constants/providers'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { resolveDiffSide, resolveLineNumber } from '@/composables/useAnchorContext'
import { parseProviderPatch } from '@/composables/useProviderPatch'
import { reportReviewRepositoryGrantRecoveries } from '@/stores/reviewRepositoryGrantRecoveries'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { commands } from '@/api/ipcCommands'
import { IpcApiError } from '@/api/ipcResult'
import type {
  DiffSide,
  DiffLine,
  DraftCommentDto,
  ProviderChangedFile,
  ProviderRepository,
  ReviewDraftDto,
  ReviewDraftVerdictDto,
  SaveReviewDraftRequest,
  SubmitReviewDraftReceipt,
  WorkspaceReview,
} from '@/types/generated/bindings'

export type ReviewDraftSyncState = 'resolving' | 'authorization' | 'unavailable' | 'unsynced' | 'saving' | 'saved' | 'error'

export interface NewDraftCommentInput {
  path: string
  side: DiffSide
  lineStart: number
  lineEnd: number
  anchorHeadOid: string
  body: string
}

export interface ReviewDraftTabState {
  context: WorkspaceReview
  localRepositoryId: string | null
  repoPath: string | null
  pullRequestId: string | null
  draft: ReviewDraftDto | null
  syncState: ReviewDraftSyncState
  error: string | null
  submitting: boolean
  submitError: string | null
  receipt: SubmitReviewDraftReceipt | null
  persistedCommentIds: Record<string, boolean>
  saveGeneration: number
  draftGeneration: number
  sessionDraft: ReviewSessionDraft | null
}

function publishSubmitFailure(id: string, record: ReviewDraftTabState): void {
  const message = record.submitError ?? record.error
  if (message === null) return
  useMessagesStore().add({ key: `review-draft-submit:${id}`,
    identity: { kind: 'review-draft-submit', subject: id }, severity: 'error',
    source: REVIEW_DRAFT_COPY.finishReviewTitle, text: message,
    detail: record.receipt?.confirmed === false ? record.receipt.detail : undefined })
}

export function reviewDraftCommentFailureKey(id: string, path: string | null): string {
  return `review-draft-comment:${id}:${path}`
}

function reanchorFailureKey(id: string, headOid: string | null): string {
  return `review-draft-reanchor:${JSON.stringify([id, headOid])}`
}

function finishUnavailableKey(id: string, baseOid: string, headOid: string): string {
  return `review:finish-unavailable:${JSON.stringify([id, baseOid, headOid])}`
}

function draftFailureIdentity(id: string, operation: string, subject: string | null = null): { kind: 'message'; subject: string } {
  const unit = operation === 'register' || operation === 'refresh' ? 'repository' : operation
  return { kind: 'message', subject: JSON.stringify([id, unit, subject]) }
}

function dismissDraftFailure(id: string, operation: string, subject: string | null = null): void {
  useMessagesStore().dismissIdentity(draftFailureIdentity(id, operation, subject))
}

function publishDraftFailure(id: string, operation: string, message: string, subject: string | null = null): void {
  const messages = useMessagesStore()
  const context = useReviewDraftsStore().records[id]?.context
  if (context === undefined) throw new Error(`Missing review draft context for ${id}`)
  const key = message === REVIEW_REPOSITORY_UNAVAILABLE
    ? reviewRepositoryUnavailableMessageKey(context) : `review-draft:${operation}:${id}`
  if (message === REVIEW_REPOSITORY_UNAVAILABLE
    && messages.items.some(item => item.key === key && item.text === message
      && item.identity.subject === draftFailureIdentity(id, operation, subject).subject)) return
  const retry = operation === 'save' && subject !== null ? {
    label: BACKGROUND_TASK_COPY.retry,
    disabled: () => useReviewDraftsStore().records[id]?.draft?.id !== subject,
    run: async () => { await useReviewDraftsStore().saveDraftNow(id) },
  } : undefined
  messages.add({ key, identity: draftFailureIdentity(id, operation, subject),
    severity: 'error', source: PROVIDER_COPY.title, text: message, action: retry })
}

export interface ReviewSessionComment {
  id: string
  path: string
  side: DiffSide
  lineStart: number
  lineEnd: number
  anchorHeadOid: string
  body: string
  updatedAt: number
}

export interface ReviewSessionDraft {
  baseOid: string
  headOid: string
  comments: ReviewSessionComment[]
}

const draftSaveTails = new WeakMap<ReviewDraftTabState, Promise<boolean>>()

interface ComposerDraft {
  baseOid: string
  headOid: string
  path: string
  side: DiffSide
  line: number
  body: string
}

function markRepositoryUnavailable(record: ReviewDraftTabState, error: { code: string, message: string }): boolean {
  if (!REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) return false
  record.saveGeneration += 1
  record.draftGeneration += 1
  record.syncState = error.code === REPOSITORY_SESSION_ERROR_CODE ? 'authorization' : 'unavailable'
  record.error = error.message
  record.submitError = null
  return true
}

function isDraftUnavailable(record: ReviewDraftTabState): boolean {
  return record.syncState === 'unavailable' || record.syncState === 'authorization'
}

function composerKey(baseOid: string, headOid: string, path: string, side: DiffSide, line: number): string {
  return JSON.stringify([baseOid, headOid, path, side, line])
}

function generateRecordId(): string {
  return crypto.randomUUID().replace(/-/g, '')
}

async function resolveLocalRepositoryId(context: WorkspaceReview): Promise<{ id: string | null, error: string | null, repoPath: string | null, authorization: boolean }> {
  try {
    const resolution = await commands.resolveReviewTabRepository(
      context.connectionId,
      context.remoteId
    )
    if (resolution.status === 'error') {
      return { id: null, error: resolution.error.code === REVIEW_REPOSITORY_NOT_IN_SESSION
        ? REVIEW_REPOSITORY_AUTHORIZATION : resolution.error.code === REVIEW_REPOSITORY_NOT_FOUND
          || resolution.error.code === REVIEW_REPOSITORY_PATH_UNAVAILABLE
          ? REVIEW_REPOSITORY_UNAVAILABLE : resolution.error.message,
      repoPath: null, authorization: resolution.error.code === REVIEW_REPOSITORY_NOT_IN_SESSION }
    }
    reportReviewRepositoryGrantRecoveries(resolution.data.grantRecoveryCount)
    return { id: resolution.data.localRepositoryId, error: null, repoPath: resolution.data.repoPath, authorization: false }
  } catch (err) {
    const code = err instanceof IpcApiError ? err.ipcError.code : null
    return { id: null, error: code === REVIEW_REPOSITORY_NOT_IN_SESSION
      ? REVIEW_REPOSITORY_AUTHORIZATION
      : code === REVIEW_REPOSITORY_NOT_FOUND || code === REVIEW_REPOSITORY_PATH_UNAVAILABLE
        ? REVIEW_REPOSITORY_UNAVAILABLE : errorMessage(err, REVIEW_DRAFT_COPY.saveFailed),
    repoPath: null, authorization: code === REVIEW_REPOSITORY_NOT_IN_SESSION }
  }
}

async function resolvePullRequestId(context: WorkspaceReview): Promise<{ id: string | null, error: string | null }> {
  try {
    const resolution = await commands.resolveReviewPullRequestId(context)
    return resolution.status === 'ok'
      ? { id: resolution.data, error: null }
      : { id: null, error: resolution.error.message }
  } catch (err) {
    return { id: null, error: errorMessage(err, REVIEW_DRAFT_COPY.saveFailed) }
  }
}

// see NGG-232
function resolveProviderRepository(context: WorkspaceReview): ProviderRepository | null {
  const dashboard = usePullRequestDashboardStore()
  const repository = dashboard.repository
  if (repository === null || repository.connectionId !== context.connectionId || repository.remoteId !== context.remoteId) return null
  return repository
}

function toSaveRequest(draft: ReviewDraftDto): SaveReviewDraftRequest {
  return {
    id: draft.id,
    pullRequestId: draft.pullRequestId,
    localRepositoryId: draft.localRepositoryId,
    worktreeId: draft.worktreeId,
    baseOid: draft.baseOid,
    headOid: draft.headOid,
    verdict: draft.verdict,
    body: draft.body,
    updatedAt: draft.updatedAt,
    comments: draft.comments.map((comment) => ({ ...comment })),
  }
}

function reconcileDraft(local: ReviewDraftDto, submitted: SaveReviewDraftRequest, server: ReviewDraftDto): { draft: ReviewDraftDto, hasLocalEdits: boolean } {
  const localIds = new Set(local.comments.map((comment) => comment.id))
  const localComments = new Map(local.comments.map((comment) => [comment.id, comment]))
  const serverIds = new Set(server.comments.map((comment) => comment.id))
  const submittedComments = new Map(submitted.comments.map((comment) => [comment.id, comment]))
  const hasLocalEdits = local.body !== submitted.body || local.verdict !== submitted.verdict
    || local.baseOid !== submitted.baseOid || local.headOid !== submitted.headOid
    || local.comments.some((comment) => {
      const sent = submittedComments.get(comment.id)
      return sent === undefined || comment.body !== sent.body || comment.updatedAt !== sent.updatedAt
    })
    || submitted.comments.some((comment) => !localIds.has(comment.id))
  const kept = server.comments.filter((comment) => localIds.has(comment.id)).map((comment) => {
    const current = localComments.get(comment.id)
    const sent = submittedComments.get(comment.id)
    if (current === undefined) return comment
    if (sent === undefined) return current
    if (current.body === sent.body && current.updatedAt === sent.updatedAt) return comment
    return { ...comment, body: current.body, updatedAt: current.updatedAt }
  })
  const added = local.comments.filter((comment) => !serverIds.has(comment.id))
  return {
    draft: {
      ...server,
      localRepositoryId: local.localRepositoryId !== submitted.localRepositoryId ? local.localRepositoryId : server.localRepositoryId,
      pullRequestId: local.pullRequestId !== submitted.pullRequestId ? local.pullRequestId : server.pullRequestId,
      worktreeId: local.worktreeId !== submitted.worktreeId ? local.worktreeId : server.worktreeId,
      state: local.state,
      body: local.body !== submitted.body ? local.body : server.body,
      verdict: local.verdict !== submitted.verdict ? local.verdict : server.verdict,
      baseOid: local.baseOid !== submitted.baseOid ? local.baseOid : server.baseOid,
      headOid: local.headOid !== submitted.headOid ? local.headOid : server.headOid,
      comments: [...kept, ...added],
    },
    hasLocalEdits,
  }
}

export const useReviewDraftsStore = defineStore('reviewDrafts', {
  state: () => ({
    records: {} as Record<string, ReviewDraftTabState>,
    timers: {} as Record<string, ReturnType<typeof setTimeout> | undefined>,
    refreshGenerations: {} as Record<string, number>,
    pullRequestRetryStates: {} as Record<string, 'waiting' | 'attempted'>,
    orphanedAnchors: {} as Record<string, string[]>,
    composerBodies: {} as Record<string, Record<string, ComposerDraft>>,
    summaryValidationInvalid: false,
  }),
  actions: {
    validateSummary(summary: string): boolean {
      if (new TextEncoder().encode(summary).byteLength <= MAX_REVIEW_SUMMARY_BYTES) {
        this.summaryValidationInvalid = false
        return true
      }
      if (!this.summaryValidationInvalid) {
        this.summaryValidationInvalid = true
        useBackgroundTasksStore().recordFailure({ kind: 'component-progress',
          subject: REVIEW_DRAFT_COPY.finishReviewTitle, identityKey: 'summary' },
          REVIEW_DRAFT_COPY.summaryTooLong, null, true)
      }
      return false
    },
    publishCommentFailure(id: string, path: string | null, failure: string,
      retry: { available: () => boolean; run: () => Promise<void> }): void {
      useMessagesStore().add({ key: reviewDraftCommentFailureKey(id, path), severity: 'error',
        source: REVIEW_DRAFT_COPY.addComment, text: failure, detail: path ?? undefined,
        action: { label: REVIEW_DRAFT_COPY.retryComment, disabled: () => !retry.available(), run: retry.run } })
    },
    async saveLineComment(id: string, baseOid: string, headOid: string, path: string, line: DiffLine,
      body: string, blocked: () => boolean, current: () => boolean): Promise<boolean> {
      const record = this.records[id]
      if (record === undefined) return false
      const retry = { available: () => this.records[id] === record && !blocked(),
        run: async () => { await this.saveLineComment(id, baseOid, headOid, path, line, body, blocked,
          () => this.records[id] === record) } }
      if (blocked()) { this.publishCommentFailure(id, path, REVIEW_DRAFT_COPY.unavailable, retry); return false }
      const lineNumber = resolveLineNumber(line)
      if (lineNumber === null) { this.publishCommentFailure(id, path, REVIEW_DRAFT_COPY.anchorUnavailable, retry); return false }
      const side = resolveDiffSide(line)
      const input: NewDraftCommentInput = { path, side, lineStart: lineNumber, lineEnd: lineNumber,
        anchorHeadOid: headOid, body }
      if (!this.isDurable(id)) {
        const saved = this.upsertSessionComment(id, baseOid, headOid, input)
        if (saved === null) this.publishCommentFailure(id, path, record.error ?? REVIEW_DRAFT_COPY.saveFailed, retry)
        else useMessagesStore().dismissKey(reviewDraftCommentFailureKey(id, path))
        return saved !== null
      }
      let contextHash: string | null
      // see NGG-232
      try {
        contextHash = await this.resolveAnchorContextHash(id, path, side, lineNumber, baseOid, headOid)
      } catch (reason: unknown) {
        dismissDraftFailure(id, `anchor:${path}`)
        this.publishCommentFailure(id, path, errorMessage(reason, REVIEW_DRAFT_COPY.anchorCheckFailed), retry)
        return false
      }
      if (!current() || this.records[id] !== record) return false
      if (contextHash === null) { this.publishCommentFailure(id, path, REVIEW_DRAFT_COPY.anchorUnavailable, retry); return false }
      const saved = this.upsertComment(id, baseOid, headOid, contextHash, input)
      if (saved === null) this.publishCommentFailure(id, path, record.syncState === 'unavailable'
        ? record.error ?? REVIEW_DRAFT_COPY.unavailable : REVIEW_DRAFT_COPY.saveFailed, retry)
      else useMessagesStore().dismissKey(reviewDraftCommentFailureKey(id, path))
      return saved !== null
    },
    publishReanchorFailure(id: string, failure: string): void {
      useMessagesStore().add({ key: reanchorFailureKey(id, this.records[id]?.draft?.headOid ?? null), severity: 'error',
        source: REVIEW_DRAFT_COPY.reanchorFailed, text: failure })
    },
    prepareFinishDraft(id: string, baseOid: string, headOid: string): { draft: ReviewDraftDto | null; refusal: string | null } {
      const draft = this.ensureDraft(id, baseOid, headOid)
      if (draft !== null) {
        useMessagesStore().dismissKey(finishUnavailableKey(id, baseOid, headOid))
        return { draft, refusal: null }
      }
      const record = this.records[id]
      const refusal = record === undefined || record.localRepositoryId === null
        ? REVIEW_DRAFT_COPY.unavailable : REVIEW_DRAFT_COPY.pullRequestUnavailable
      useMessagesStore().add({ key: finishUnavailableKey(id, baseOid, headOid), severity: 'error',
        source: PROVIDER_COPY.title, text: refusal })
      return { draft: null, refusal }
    },
    composerBody(id: string, baseOid: string, headOid: string, path: string, side: DiffSide, line: number): string {
      return this.composerBodies[id]?.[composerKey(baseOid, headOid, path, side, line)]?.body ?? ''
    },
    setComposerBody(id: string, baseOid: string, headOid: string, path: string, side: DiffSide, line: number, body: string): void {
      if (this.records[id] === undefined) return
      const key = composerKey(baseOid, headOid, path, side, line)
      if (body.length === 0) {
        delete this.composerBodies[id]?.[key]
        return
      }
      const bodies = this.composerBodies[id] ?? {}
      if (bodies[key] === undefined && Object.keys(bodies).length >= MAX_REVIEW_COMPOSER_BODIES_PER_PR) {
        const oldestKey = Object.keys(bodies)[0]
        if (oldestKey !== undefined) delete bodies[oldestKey]
      }
      bodies[key] = { baseOid, headOid, path, side, line, body }
      this.composerBodies[id] = bodies
    },
    // see NGG-341, NGG-232
    isDurable(id: string): boolean {
      const record = this.records[id]
      return record !== undefined && record.localRepositoryId !== null && record.pullRequestId !== null
    },
    async register(id: string, context: WorkspaceReview): Promise<void> {
      this.refreshGenerations[id] = 0
      delete this.pullRequestRetryStates[id]
      this.records[id] = {
        context: { ...context },
        localRepositoryId: null,
        repoPath: null,
        pullRequestId: null,
        draft: null,
        syncState: 'resolving',
        error: null,
        submitting: false,
        submitError: null,
        receipt: null,
        persistedCommentIds: {},
        saveGeneration: 0,
        draftGeneration: 0,
        sessionDraft: null,
      }

      const pendingRecord = this.records[id]
      const [{ id: localRepositoryId, error: repoError, repoPath, authorization }, { id: pullRequestId, error: pullRequestError }] = await Promise.all([
        resolveLocalRepositoryId(context), resolvePullRequestId(context),
      ])
      const record = this.records[id]
      if (record === pendingRecord && record.syncState === 'resolving') {
        record.localRepositoryId = localRepositoryId
        record.repoPath = repoPath
        record.pullRequestId = pullRequestId
        if (localRepositoryId !== null && pullRequestId !== null) {
          record.syncState = 'unsynced'
          record.error = null
          dismissDraftFailure(id, 'register')
        } else {
          record.syncState = authorization ? 'authorization' : 'unavailable'
          record.error = repoError ?? pullRequestError ?? REVIEW_DRAFT_COPY.unavailable
          publishDraftFailure(id, 'register', record.error)
        }
        if (this.pullRequestRetryStates[id] === 'waiting' && record.pullRequestId === null) {
          void this.retryPullRequestIdAfterLoad(id)
        }
      }
    },
    async retryPullRequestIdAfterLoad(id: string): Promise<void> {
      const record = this.records[id]
      if (record === undefined || record.pullRequestId !== null
        || this.pullRequestRetryStates[id] === 'attempted') return
      if (record.syncState === 'resolving') {
        this.pullRequestRetryStates[id] = 'waiting'
        return
      }
      this.pullRequestRetryStates[id] = 'attempted'
      await this.refreshRepository(id)
    },
    async refreshRepository(id: string): Promise<void> {
      const record = this.records[id]
      if (record === undefined) return
      const wasUnavailable = isDraftUnavailable(record)
      const saveGeneration = record.saveGeneration
      const draftGeneration = record.draftGeneration
      const draftId = record.draft?.id ?? null
      const refreshGeneration = (this.refreshGenerations[id] ?? 0) + 1
      this.refreshGenerations[id] = refreshGeneration
      const [{ id: localRepositoryId, error: repoError, repoPath, authorization }, { id: pullRequestId, error: pullRequestError }] = await Promise.all([
        resolveLocalRepositoryId(record.context), resolvePullRequestId(record.context),
      ])
      const unavailable = localRepositoryId === null || pullRequestId === null
      if (this.records[id] !== record || this.refreshGenerations[id] !== refreshGeneration
        || (!unavailable && (record.draftGeneration !== draftGeneration || (record.draft?.id ?? null) !== draftId
          || (isDraftUnavailable(record) && record.saveGeneration !== saveGeneration)
          || (!wasUnavailable && isDraftUnavailable(record))))) return
      if (record.localRepositoryId === localRepositoryId && record.repoPath === repoPath
        && record.pullRequestId === pullRequestId && !isDraftUnavailable(record)) return
      record.draftGeneration += 1
      const bindingChanged = record.localRepositoryId !== localRepositoryId || record.pullRequestId !== pullRequestId
      if (bindingChanged) {
        record.saveGeneration += 1
        if (record.draft !== null && localRepositoryId !== null && pullRequestId !== null) {
          record.draft.localRepositoryId = localRepositoryId
          record.draft.pullRequestId = pullRequestId
          record.draft.worktreeId = null
        }
      }
      record.localRepositoryId = localRepositoryId
      record.repoPath = repoPath
      record.pullRequestId = pullRequestId
      record.syncState = authorization ? 'authorization' : unavailable ? 'unavailable' : 'unsynced'
      record.error = repoError ?? pullRequestError
      if (record.error !== null) publishDraftFailure(id, 'refresh', record.error)
      else dismissDraftFailure(id, 'refresh')
      if (record.draft !== null && localRepositoryId !== null && pullRequestId !== null
        && (bindingChanged || (wasUnavailable && record.draft.state === 'drafting'))) {
        void this.saveDraftNow(id)
      }
    },
    async close(id: string): Promise<void> {
      const timer = this.timers[id]
      const record = this.records[id]
      if (timer !== undefined) { clearTimeout(timer); delete this.timers[id] }
      if (record !== undefined && record.draft !== null) {
        const needsSave = timer !== undefined || record.syncState !== 'saved'
        if (needsSave && (record.localRepositoryId === null || record.pullRequestId === null
          || !await this.saveDraftNow(id))) return
        if (this.records[id] === record && record.syncState !== 'saved') return
      }
      if (this.records[id] !== record) return
      delete this.records[id]
      delete this.refreshGenerations[id]
      delete this.pullRequestRetryStates[id]
      delete this.composerBodies[id]
      delete this.orphanedAnchors[id]
    },
    async reconcileOnHeadMove(id: string, baseOid: string, headOid: string): Promise<boolean> {
      const record = this.records[id]
      if (record === undefined) return false
      const preceding = draftSaveTails.get(record)
      if (preceding !== undefined) await preceding
      const draft = record.draft
      if (this.records[id] !== record || draft === null || draft.comments.length === 0
        || draft.headOid === headOid) return false
      if (record.repoPath === null) {
        this.publishReanchorFailure(id, REVIEW_DRAFT_COPY.reanchorFailed)
        return false
      }
      draft.baseOid = baseOid
      draft.headOid = headOid
      delete this.orphanedAnchors[id]
      if (!await this.saveDraftNow(id)) return false
      try {
        const result = await commands.reconcileReviewDraftAnchors(record.repoPath, draft.id)
        if (this.records[id] !== record || record.draft?.headOid !== headOid) return false
        if (result.status === 'error') { this.publishReanchorFailure(id, result.error.message); return false }
        const orphaned = result.data.outcomes.filter(outcome => outcome.kind === 'orphaned').map(outcome => outcome.commentId)
        this.orphanedAnchors[id] = orphaned
        for (const outcome of result.data.outcomes) {
          if (outcome.kind !== 'relocated') continue
          const comment = record.draft?.comments.find(entry => entry.id === outcome.commentId)
          if (comment !== undefined) {
            comment.lineStart = outcome.lineStart
            comment.lineEnd = outcome.lineEnd
            comment.anchorHeadOid = headOid
            comment.anchorState = 'fresh'
          }
        }
        useMessagesStore().dismissKey(reanchorFailureKey(id, headOid))
        return true
      } catch (reason: unknown) {
        if (this.records[id] === record) this.publishReanchorFailure(id, errorMessage(reason, REVIEW_DRAFT_COPY.reanchorFailed))
        return false
      }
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
        updatedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND),
        comments: [],
      }
      record.draftGeneration += 1
      return record.draft
    },
    pendingCount(id: string): number {
      const record = this.records[id]
      return (record?.draft?.comments.length ?? 0) + (record?.sessionDraft?.comments.length ?? 0)
    },
    syncSessionIdentity(id: string, baseOid: string, headOid: string, files?: readonly ProviderChangedFile[]): void {
      const record = this.records[id]
      if (record === undefined) return
      if (record.sessionDraft !== null && record.sessionDraft !== undefined
        && (record.sessionDraft.baseOid !== baseOid || record.sessionDraft.headOid !== headOid)) record.sessionDraft = null
      if (files === undefined) return
      const stored = Object.values(this.composerBodies[id] ?? {})
      if (stored.length === 0) return
      const wantedPaths = new Set(stored.map((draft) => draft.path))
      const wantedAnchors = new Set(stored.map((draft) => composerKey(baseOid, headOid, draft.path, draft.side, draft.line)))
      const validAnchors = new Set<string>()
      const missingPatches = new Set<string>()
      for (const file of files) {
        if (!wantedPaths.has(file.path)) continue
        if (file.patch === null) { missingPatches.add(file.path); continue }
        for (const hunk of parseProviderPatch(file.patch)) {
          for (const line of hunk.lines) {
            const lineNumber = resolveLineNumber(line)
            if (lineNumber === null) continue
            const key = composerKey(baseOid, headOid, file.path, resolveDiffSide(line), lineNumber)
            if (wantedAnchors.has(key)) validAnchors.add(key)
          }
        }
      }
      const retained: Record<string, ComposerDraft> = {}
      for (const draft of stored) {
        const key = composerKey(baseOid, headOid, draft.path, draft.side, draft.line)
        if (!validAnchors.has(key) && !missingPatches.has(draft.path)) continue
        if (retained[key] === undefined || (draft.baseOid === baseOid && draft.headOid === headOid)) {
          retained[key] = { ...draft, baseOid, headOid }
        }
      }
      this.composerBodies[id] = retained
    },
    upsertSessionComment(id: string, baseOid: string, headOid: string, input: NewDraftCommentInput): ReviewSessionComment | null {
      const record = this.records[id]
      if (record === undefined || record.localRepositoryId !== null) return null
      this.syncSessionIdentity(id, baseOid, headOid)
      if (record.sessionDraft === null || record.sessionDraft === undefined) {
        record.sessionDraft = { baseOid, headOid, comments: [] }
      }
      const comment: ReviewSessionComment = {
        id: generateRecordId(),
        path: input.path,
        side: input.side,
        lineStart: input.lineStart,
        lineEnd: input.lineEnd,
        anchorHeadOid: input.anchorHeadOid,
        body: input.body,
        updatedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND),
      }
      record.sessionDraft.comments = [...record.sessionDraft.comments, comment]
      const inserted = record.sessionDraft.comments.find((entry) => entry.id === comment.id)
      if (inserted === undefined) throw new Error(REVIEW_DRAFT_COPY.commentInsertMissing)
      return inserted
    },
    scheduleSave(id: string): void {
      const timer = this.timers[id]
      if (timer !== undefined) { clearTimeout(timer); delete this.timers[id] }
      const record = this.records[id]
      if (record !== undefined && isDraftUnavailable(record)) return
      if (record?.draft !== null && record?.draft !== undefined) record.syncState = 'unsynced'
      this.timers[id] = setTimeout(() => { void this.saveDraftNow(id) }, REVIEW_DRAFT_SAVE_DELAY_MS)
    },
    // see NGG-232
    upsertComment(id: string, baseOid: string, headOid: string, contextHash: string, input: NewDraftCommentInput): DraftCommentDto | null {
      const draft = this.ensureDraft(id, baseOid, headOid)
      if (draft === null) return null
      const commentId = generateRecordId()
      draft.comments = [...draft.comments, {
        id: commentId,
        reviewDraftId: draft.id,
        path: input.path,
        side: input.side,
        lineStart: input.lineStart,
        lineEnd: input.lineEnd,
        contextHash,
        body: input.body,
        anchorHeadOid: input.anchorHeadOid,
        anchorState: 'fresh',
        updatedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND),
      }]
      this.scheduleSave(id)
      const inserted = draft.comments.find((entry) => entry.id === commentId)
      if (inserted === undefined) throw new Error(REVIEW_DRAFT_COPY.commentInsertMissing)
      return inserted
    },
    async resolveAnchorContextHash(id: string, path: string, side: DiffSide, lineNumber: number, baseOid: string, headOid: string): Promise<string | null> {
      const record = this.records[id]
      if (record === undefined || lineNumber <= 0) return null
      const repoPath = record.repoPath
      if (repoPath == null) return null
      try {
        const result = await commands.computeAnchorContextHash({
          repoPath,
          filePath: path,
          side,
          lineStart: lineNumber,
          lineEnd: lineNumber,
          baseOid,
          headOid,
        })
        if (this.records[id] !== record) return null
        if (result.status === 'error') throw new IpcApiError(result.error)
        dismissDraftFailure(id, `anchor:${path}`)
        return result.data
      } catch (reason) {
        if (this.records[id] !== record) return null
        publishDraftFailure(id, `anchor:${path}`, errorMessage(reason, REVIEW_DRAFT_COPY.anchorCheckFailed))
        throw reason
      }
    },
    updateCommentBody(id: string, commentId: string, body: string): void {
      const sessionComment = this.records[id]?.sessionDraft?.comments.find((entry) => entry.id === commentId)
      if (sessionComment !== undefined) {
        sessionComment.body = body
        sessionComment.updatedAt = Math.floor(Date.now() / MILLISECONDS_PER_SECOND)
        return
      }
      const draft = this.records[id]?.draft
      if (draft === null || draft === undefined) return
      const comment = draft.comments.find((entry) => entry.id === commentId)
      if (comment === undefined) return
      comment.body = body
      comment.updatedAt = Math.floor(Date.now() / MILLISECONDS_PER_SECOND)
      this.scheduleSave(id)
    },
    async removeComment(id: string, commentId: string): Promise<boolean> {
      const record = this.records[id]
      const sessionDraft = record?.sessionDraft
      if (sessionDraft !== null && sessionDraft !== undefined
        && sessionDraft.comments.some((comment) => comment.id === commentId)) {
        sessionDraft.comments = sessionDraft.comments.filter((comment) => comment.id !== commentId)
        return true
      }
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null) return false
      if (isDraftUnavailable(record)) return false
      const wasPersisted = record.persistedCommentIds[commentId] === true
      if (wasPersisted) {
        try {
          const result = await commands.deleteDraftComment(commentId)
          if (this.records[id] !== record || record.draft?.id !== draft.id) return false
          if (result.status === 'error') {
            if (!isDraftUnavailable(record) && !markRepositoryUnavailable(record, result.error)) record.error = result.error.message
            if (record.error !== null) publishDraftFailure(id, 'remove-comment', record.error, commentId)
            return false
          }
          if (!result.data) {
            record.error = REVIEW_DRAFT_COPY.deleteFailed
            publishDraftFailure(id, 'remove-comment', record.error, commentId)
            return false
          }
        } catch (error) {
          if (this.records[id] === record && record.draft?.id === draft.id && !isDraftUnavailable(record)) {
            record.error = errorMessage(error, REVIEW_DRAFT_COPY.saveFailed)
            publishDraftFailure(id, 'remove-comment', record.error, commentId)
          }
          return false
        }
      }
      const currentDraft = record.draft
      if (this.records[id] !== record || currentDraft === null || currentDraft.id !== draft.id
        || (!wasPersisted && isDraftUnavailable(record))) return false
      currentDraft.comments = currentDraft.comments.filter((comment) => comment.id !== commentId)
      delete record.persistedCommentIds[commentId]
      if (wasPersisted) record.draftGeneration += 1
      if (!isDraftUnavailable(record)) {
        record.syncState = 'unsynced'
        if (wasPersisted) void this.saveDraftNow(id)
        else this.scheduleSave(id)
      }
      if (wasPersisted) dismissDraftFailure(id, 'remove-comment', commentId)
      return true
    },
    async saveDraftNow(id: string): Promise<boolean> {
      const timer = this.timers[id]
      if (timer !== undefined) { clearTimeout(timer); delete this.timers[id] }
      const record = this.records[id]
      if (record === undefined || record.draft === null) return false
      const preceding = draftSaveTails.get(record)
      const save = async (): Promise<boolean> => {
        if (preceding !== undefined) await preceding
        if (this.records[id] !== record || record.draft === null || isDraftUnavailable(record)) return false
        if (record.localRepositoryId === null) {
          record.error = REVIEW_DRAFT_COPY.unavailable
          record.syncState = 'unavailable'
          publishDraftFailure(id, 'save', record.error, record.draft.id)
          return false
        }
        record.error = null
        record.syncState = 'saving'
        const generation = ++record.saveGeneration
        const draft = record.draft
        const request = toSaveRequest(draft)
        try {
          const result = await commands.saveReviewDraft(request)
          const currentDraft = record.draft
          if (this.records[id] !== record || currentDraft === null || currentDraft.id !== draft.id) return false
          if (result.status === 'error') {
            if (record.saveGeneration !== generation) return false
            if (!markRepositoryUnavailable(record, result.error)) {
              record.error = result.error.message
              record.syncState = 'error'
            }
            if (record.error !== null) publishDraftFailure(id, 'save', record.error, draft.id)
            return false
          }
          const reconciled = reconcileDraft(currentDraft, request, result.data)
          record.draft = reconciled.draft
          const currentCommentIds = new Set(reconciled.draft.comments.map((comment) => comment.id))
          for (const comment of result.data.comments) {
            if (currentCommentIds.has(comment.id)) record.persistedCommentIds[comment.id] = true
          }
          record.draftGeneration += 1
          if (record.saveGeneration !== generation || isDraftUnavailable(record)) return false
          record.error = null
          record.syncState = reconciled.hasLocalEdits ? 'unsynced' : 'saved'
          dismissDraftFailure(id, 'save', draft.id)
          return true
        } catch (error) {
          if (record.saveGeneration !== generation) return false
          record.error = errorMessage(error, REVIEW_DRAFT_COPY.saveFailed)
          record.syncState = 'error'
          publishDraftFailure(id, 'save', record.error, draft.id)
          return false
        }
      }
      const current = save()
      draftSaveTails.set(record, current)
      try {
        return await current
      } finally {
        if (draftSaveTails.get(record) === current) draftSaveTails.delete(record)
      }
    },
    async discardDraft(id: string): Promise<boolean> {
      const record = this.records[id]
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null || isDraftUnavailable(record)) return false
      const preceding = draftSaveTails.get(record)
      const discard = async (): Promise<boolean> => {
        if (preceding !== undefined) await preceding
        if (this.records[id] !== record || record.draft?.id !== draft.id || isDraftUnavailable(record)) return false
        record.saveGeneration += 1
        record.error = null
        try {
          const result = await commands.discardReviewDraft(draft.id)
          if (this.records[id] !== record || record.draft?.id !== draft.id) return false
          if (result.status === 'error') {
            if (isDraftUnavailable(record)) return false
            if (!markRepositoryUnavailable(record, result.error)) record.error = result.error.message
            if (record.error !== null) publishDraftFailure(id, 'discard', record.error, draft.id)
            return false
          }
          record.draft = null
          record.draftGeneration += 1
          record.persistedCommentIds = {}
          record.syncState = record.syncState === 'authorization' ? 'authorization'
            : isDraftUnavailable(record) || record.localRepositoryId === null ? 'unavailable' : 'unsynced'
          dismissDraftFailure(id, 'discard', draft.id)
          return true
        } catch (error) {
          if (this.records[id] === record && record.draft?.id === draft.id && !isDraftUnavailable(record)) {
            record.error = errorMessage(error, REVIEW_DRAFT_COPY.saveFailed)
            publishDraftFailure(id, 'discard', record.error, draft.id)
          }
          return false
        }
      }
      const current = discard()
      draftSaveTails.set(record, current)
      try {
        return await current
      } finally {
        if (draftSaveTails.get(record) === current) draftSaveTails.delete(record)
      }
    },
    async submitDraft(id: string, verdict: ReviewDraftVerdictDto, body: string): Promise<boolean> {
      const record = this.records[id]
      // see NGG-232
      if (record === undefined || record.submitting) return false
      if ((record.sessionDraft?.comments.length ?? 0) > 0) {
        record.submitError = REVIEW_DRAFT_COPY.sessionSubmitUnavailable
        publishSubmitFailure(id, record)
        return false
      }
      const draft = record.draft
      if (draft === undefined || draft === null) {
        record.submitError = record.error ?? REVIEW_DRAFT_COPY.unavailable
        publishSubmitFailure(id, record)
        return false
      }
      const repository = resolveProviderRepository(record.context)
      if (repository === null) {
        record.submitError = REVIEW_DRAFT_COPY.unavailable
        publishSubmitFailure(id, record)
        return false
      }
      record.submitting = true
      record.submitError = null
      draft.verdict = verdict
      draft.body = body
      let draftGeneration = record.draftGeneration
      let savedDraft = false
      try {
        const saved = await this.saveDraftNow(id)
        if (!saved) {
          if (this.records[id] === record && record.draft?.id === draft.id) {
            record.submitError = record.error ?? REVIEW_DRAFT_COPY.saveFailed
          }
          return false
        }
        savedDraft = true
        draftGeneration = record.draftGeneration
        const result = await commands.submitReviewDraft({
          reviewDraftId: draft.id,
          repository,
          number: record.context.number,
        })
        if (this.records[id] !== record || record.draft?.id !== draft.id) return false
        if (result.status === 'error') {
          if (result.error.code === 'review_partially_submitted' && record.draft !== null) {
            record.draft = { ...record.draft, state: 'unconfirmed' }
            record.draftGeneration += 1
            record.submitError = REVIEW_DRAFT_COPY.submitPartial
          } else if (record.draftGeneration === draftGeneration && !markRepositoryUnavailable(record, result.error)) {
            record.submitError = result.error.message
          }
          return false
        }
        record.receipt = result.data
        if (result.data.confirmed) {
          record.draft = null
          record.draftGeneration += 1
          record.persistedCommentIds = {}
          record.syncState = record.syncState === 'authorization' ? 'authorization'
            : isDraftUnavailable(record) || record.localRepositoryId === null ? 'unavailable' : 'unsynced'
          useMessagesStore().dismissKey(`review-draft-submit:${id}`)
        } else if (record.draft !== null) {
          // see NGG-232
          record.draft = { ...record.draft, state: 'unconfirmed' }
          record.draftGeneration += 1
          record.submitError = REVIEW_DRAFT_COPY.submitUncertain
        }
        return result.data.confirmed
      } catch (error) {
        if (this.records[id] === record && record.draft?.id === draft.id && record.draftGeneration === draftGeneration) {
          record.submitError = errorMessage(error, REVIEW_DRAFT_COPY.saveFailed)
          record.receipt = { confirmed: false, receiptId: null, detail: REVIEW_DRAFT_COPY.submitUncertain }
        }
        return false
      } finally {
        record.submitting = false
        if (savedDraft && this.records[id] === record) publishSubmitFailure(id, record)
      }
    },
    // see NGG-232, NGG-348
    async reopenDraft(id: string): Promise<boolean> {
      const record = this.records[id]
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null) return false
      const draftGeneration = record.draftGeneration
      try {
        const result = await commands.reopenUnconfirmedReviewDraft(draft.id)
        const currentDraft = record.draft
        if (this.records[id] !== record || currentDraft === null || currentDraft.id !== draft.id) return false
        if (result.status === 'error') {
          if (record.draftGeneration === draftGeneration) {
            record.error = result.error.message
            publishDraftFailure(id, 'reopen', record.error, draft.id)
          }
          return false
        }
        record.draft = { ...currentDraft, state: 'drafting' }
        record.draftGeneration += 1
        record.receipt = null
        record.submitError = null
        dismissDraftFailure(id, 'reopen', draft.id)
        return true
      } catch (error) {
        if (this.records[id] === record && record.draft?.id === draft.id && record.draftGeneration === draftGeneration) {
          record.error = errorMessage(error, REVIEW_DRAFT_COPY.saveFailed)
          publishDraftFailure(id, 'reopen', record.error, draft.id)
        }
        return false
      }
    },
    async reconcileSubmission(id: string): Promise<boolean> {
      const record = this.records[id]
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null) return false
      const draftGeneration = record.draftGeneration
      const repository = resolveProviderRepository(record.context)
      if (repository === null) {
        record.submitError = REVIEW_DRAFT_COPY.unavailable
        publishSubmitFailure(id, record)
        return false
      }
      let resolved = false
      try {
        const result = await commands.reconcileReviewDraftSubmission({
          reviewDraftId: draft.id,
          repository,
          number: record.context.number,
        })
        if (this.records[id] !== record || record.draft?.id !== draft.id) return false
        if (result.status === 'ok' && result.data.status === 'submitted') {
          record.draft = null
          record.draftGeneration += 1
          record.persistedCommentIds = {}
          record.receipt = null
          record.submitError = null
          if (!isDraftUnavailable(record)) record.error = null
          record.syncState = record.syncState === 'authorization' ? 'authorization'
            : isDraftUnavailable(record) || record.localRepositoryId === null ? 'unavailable' : 'unsynced'
          useMessagesStore().dismissKey(`review-draft-submit:${id}`)
          resolved = true
          return true
        }
        if (record.draftGeneration !== draftGeneration) return false
        if (result.status === 'error') {
          if (!markRepositoryUnavailable(record, result.error)) record.submitError = result.error.message
          return false
        }
        record.error = null
        record.draftGeneration += 1
        const outcome = result.data
        if (outcome.status === 'returnedToDraft') {
          record.draft = { ...draft, state: 'drafting' }
          record.receipt = null
          record.submitError = null
          useMessagesStore().dismissKey(`review-draft-submit:${id}`)
          resolved = true
          return true
        }
        if (draft.state === 'submitting') record.draft = { ...draft, state: 'unconfirmed' }
        if (outcome.status === 'partial') {
          record.submitError = REVIEW_DRAFT_COPY.reconcilePartial(outcome.posted, outcome.expected)
        } else if (outcome.status === 'staged') {
          record.submitError = REVIEW_DRAFT_COPY.reconcileStaged
        } else {
          record.submitError = REVIEW_DRAFT_COPY.reconcileUndetermined
        }
        return false
      } catch (error) {
        if (this.records[id] === record && record.draft?.id === draft.id && record.draftGeneration === draftGeneration) {
          record.submitError = errorMessage(error, REVIEW_DRAFT_COPY.saveFailed)
        }
        return false
      } finally {
        if (this.records[id] === record && !resolved) publishSubmitFailure(id, record)
      }
    },
    async confirmSubmission(id: string): Promise<boolean> {
      const record = this.records[id]
      const draft = record?.draft
      if (record === undefined || draft === undefined || draft === null) return false
      const draftGeneration = record.draftGeneration
      try {
        const result = await commands.confirmReviewDraftSubmission(draft.id)
        if (this.records[id] !== record || record.draft?.id !== draft.id) return false
        if (result.status === 'error') {
          if (record.draftGeneration === draftGeneration) {
            record.error = result.error.message
            publishDraftFailure(id, 'confirm', record.error, draft.id)
          }
          return false
        }
        record.draft = null
        record.draftGeneration += 1
        record.persistedCommentIds = {}
        record.receipt = null
        record.submitError = null
        record.syncState = record.syncState === 'authorization' ? 'authorization'
            : isDraftUnavailable(record) || record.localRepositoryId === null ? 'unavailable' : 'unsynced'
        dismissDraftFailure(id, 'confirm', draft.id)
        useMessagesStore().dismissKey(`review-draft-submit:${id}`)
        return true
      } catch (error) {
        if (this.records[id] === record && record.draft?.id === draft.id && record.draftGeneration === draftGeneration) {
          record.error = errorMessage(error, REVIEW_DRAFT_COPY.saveFailed)
          publishDraftFailure(id, 'confirm', record.error, draft.id)
        }
        return false
      }
    },
  },
})
