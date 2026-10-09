import { computed, getCurrentScope, nextTick, onScopeDispose, ref, watch } from 'vue'
import type { ComputedRef, Ref } from 'vue'

import { resolveDiffSide, resolveLineNumber } from '@/composables/useAnchorContext'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import type { ReviewDraftTabState } from '@/stores/reviewDrafts'
import type { ReviewSessionComment } from '@/stores/reviewDrafts'
import type { DiffLine, DraftCommentDto, ProviderReviewComment } from '@/types/generated/bindings'

type PendingLineComment = DraftCommentDto | ReviewSessionComment

export interface ReviewLineCommentsInput {
  reviewTabId: () => string | null
  baseOid: () => string | null
  headOid: () => string | null
  comments: () => readonly ProviderReviewComment[]
  prAuthor: () => string
  localAnalysisMode: () => boolean
}

export interface ReviewLineComments {
  commentingLine: Readonly<Ref<DiffLine | null>>
  commentingPath: Readonly<Ref<string | null>>
  replyingKey: Readonly<Ref<string | null>>
  editingCommentId: Readonly<Ref<string | null>>
  actionError: Readonly<Ref<string | null>>
  prAuthor: ComputedRef<string>
  draftRecord: ComputedRef<ReviewDraftTabState | undefined>
  draftsUnavailable: ComputedRef<boolean>
  draftsResolving: ComputedRef<boolean>
  draftsSaving: ComputedRef<boolean>
  draftLocked: ComputedRef<boolean>
  commentActionsDisabled: ComputedRef<boolean>
  lineKey: (line: DiffLine) => string
  commentLineLabel: (line: DiffLine) => string | undefined
  commentAffordanceLabel: (path: string, line: DiffLine) => string | undefined
  commentActionTitle: () => string | undefined
  commentsFor: (path: string, line: DiffLine) => readonly PendingLineComment[]
  publishedThreadFor: (path: string, line: DiffLine) => readonly ProviderReviewComment[]
  activeComposerMatches: (path: string, line: DiffLine) => boolean
  lineHasExpandedContent: (path: string, line: DiffLine) => boolean
  openComposer: (path: string, line: DiffLine, trigger: Element | null, focusComposer: () => void) => void
  closeComposer: () => void
  discardComposer: () => void
  composerBody: (path: string, line: DiffLine) => string
  setComposerBody: (path: string, line: DiffLine, body: string) => void
  openReply: (line: DiffLine) => void
  closeReply: () => void
  saveLineComment: (path: string, line: DiffLine, body: string) => Promise<void>
  saveActiveComposerComment: (body: string) => void
  removeLineComment: (commentId: string) => Promise<void>
  startEditComment: (commentId: string) => void
  cancelEditComment: () => void
  saveEditComment: (commentId: string, body: string) => void
}

const openComposerOwners = new Set<symbol>()
const openComposerRevision = ref(0)

export const reviewComposerOpen: ComputedRef<boolean> = computed(() => {
  void openComposerRevision.value
  return openComposerOwners.size > 0
})

export function useReviewLineComments(input: ReviewLineCommentsInput): ReviewLineComments {
  const drafts = useReviewDraftsStore()
  const owner = Symbol('reviewLineComments')

  const commentingLine = ref<DiffLine | null>(null)
  const commentingPath = ref<string | null>(null)
  const commentingTrigger = ref<Element | null>(null)
  const replyingKey = ref<string | null>(null)
  const editingCommentId = ref<string | null>(null)
  const actionError = ref<string | null>(null)

  const draftRecord = computed(() => {
    const reviewTabId = input.reviewTabId()
    return reviewTabId ? drafts.records[reviewTabId] : undefined
  })
  const draftsUnavailable = computed(() => draftRecord.value?.syncState === 'unavailable')
  const sessionOnly = computed(() => {
    const reviewTabId = input.reviewTabId()
    return reviewTabId !== null && draftRecord.value !== undefined && !drafts.isDurable(reviewTabId)
  })
  const draftsResolving = computed(() => draftRecord.value?.syncState === 'resolving')
  const draftsSaving = computed(() => draftRecord.value?.syncState === 'saving')
  // see NGG-232 M3: backend rejects content mutation outside Drafting
  // (draft_comment.rs ensure_content_mutable); mirror that in the UI gate.
  const draftLocked = computed(() => {
    const state = draftRecord.value?.draft?.state
    return state !== undefined && state !== 'drafting'
  })
  const commentActionsDisabled = computed(() => input.localAnalysisMode() || draftsResolving.value || draftLocked.value)

  watch([() => input.reviewTabId(), () => input.baseOid(), () => input.headOid()], ([id, baseOid, headOid]) => {
    if (id !== null && baseOid !== null && headOid !== null) drafts.syncSessionIdentity(id, baseOid, headOid)
    closeComposer()
    closeReply()
    cancelEditComment()
  }, { flush: 'sync' })

  function releaseComposerOwnership(): void {
    if (!openComposerOwners.delete(owner)) return
    openComposerRevision.value += 1
  }
  watch(() => commentingLine.value !== null || replyingKey.value !== null || editingCommentId.value !== null, (open) => {
    const changed = open ? !openComposerOwners.has(owner) : openComposerOwners.has(owner)
    if (!changed) return
    if (open) openComposerOwners.add(owner)
    else openComposerOwners.delete(owner)
    openComposerRevision.value += 1
  }, { flush: 'sync' })
  if (getCurrentScope() !== undefined) onScopeDispose(releaseComposerOwnership)

  function lineKey(line: DiffLine): string {
    const lineNumber = resolveLineNumber(line)
    return lineNumber === null ? `${resolveDiffSide(line)}:none:${line.content}` : `${resolveDiffSide(line)}:${lineNumber}`
  }
  function commentLineLabel(line: DiffLine): string | undefined {
    const lineNumber = resolveLineNumber(line)
    return lineNumber === null ? undefined : draftCopy.addCommentAt(resolveDiffSide(line), lineNumber)
  }
  function commentAffordanceLabel(path: string, line: DiffLine): string | undefined {
    const lineNumber = resolveLineNumber(line)
    return lineNumber === null ? undefined : draftCopy.addCommentInFile(resolveDiffSide(line), lineNumber, path)
  }
  function commentActionTitle(): string | undefined {
    if (input.localAnalysisMode()) return draftCopy.localAnalysisTitle
    if (draftsResolving.value) return draftCopy.resolvingTitle
    return draftLocked.value ? draftCopy.unconfirmedTitle : undefined
  }
  function commentsFor(path: string, line: DiffLine): readonly PendingLineComment[] {
    const reviewTabId = input.reviewTabId()
    if (!reviewTabId) return []
    const lineNumber = resolveLineNumber(line)
    if (lineNumber === null) return []
    const record = drafts.records[reviewTabId]
    const comments = [...(record?.draft?.comments ?? []), ...(record?.sessionDraft?.comments ?? [])]
    const side = resolveDiffSide(line)
    return comments.filter((comment) => comment.path === path && comment.side === side
      && comment.lineStart <= lineNumber && lineNumber <= comment.lineEnd)
  }
  // see NGG-232 L1: ProviderReviewComment has no side field (shared-types
  // provider.rs), so a same-line old/new-side collision can't be split here.
  function publishedThreadFor(path: string, line: DiffLine): readonly ProviderReviewComment[] {
    const lineNumber = resolveLineNumber(line)
    if (lineNumber === null) return []
    const all = input.comments()
    const roots = all.filter((comment) => comment.path === path && comment.line !== null && Number(comment.line) === lineNumber)
    if (roots.length === 0) return []
    const threadIds = new Set(roots.map((comment) => comment.threadId).filter((id): id is string => id !== null))
    if (threadIds.size === 0) return roots
    return all.filter((comment) => (comment.threadId !== null && threadIds.has(comment.threadId))
      || (comment.path === path && comment.line !== null && Number(comment.line) === lineNumber))
  }
  function activeComposerMatches(path: string, line: DiffLine): boolean {
    return commentingLine.value !== null && commentingPath.value === path && lineKey(commentingLine.value) === lineKey(line)
  }
  function composerAnchor(path: string, line: DiffLine): { id: string; baseOid: string; headOid: string; path: string; side: ReturnType<typeof resolveDiffSide>; lineNumber: number } | null {
    const id = input.reviewTabId()
    const baseOid = input.baseOid()
    const headOid = input.headOid()
    const lineNumber = resolveLineNumber(line)
    if (id === null || baseOid === null || headOid === null || lineNumber === null) return null
    return { id, baseOid, headOid, path, side: resolveDiffSide(line), lineNumber }
  }
  function composerBody(path: string, line: DiffLine): string {
    const anchor = composerAnchor(path, line)
    return anchor === null ? '' : drafts.composerBody(anchor.id, anchor.baseOid, anchor.headOid, anchor.path, anchor.side, anchor.lineNumber)
  }
  function setComposerBody(path: string, line: DiffLine, body: string): void {
    const anchor = composerAnchor(path, line)
    if (anchor !== null) drafts.setComposerBody(anchor.id, anchor.baseOid, anchor.headOid, anchor.path, anchor.side, anchor.lineNumber, body)
  }
  function discardComposer(): void {
    const line = commentingLine.value
    const path = commentingPath.value
    if (line !== null && path !== null) setComposerBody(path, line, '')
    closeComposer()
  }
  function clearSubmittedComposer(path: string, line: DiffLine, body: string): void {
    if (!activeComposerMatches(path, line) || composerBody(path, line) !== body) return
    setComposerBody(path, line, '')
    closeComposer()
  }
  function lineHasExpandedContent(path: string, line: DiffLine): boolean {
    return commentsFor(path, line).length > 0
      || publishedThreadFor(path, line).length > 0
      || activeComposerMatches(path, line)
      || replyingKey.value === lineKey(line)
  }
  function openComposer(path: string, line: DiffLine, trigger: Element | null, focusComposer: () => void): void {
    if (commentActionsDisabled.value) return
    actionError.value = null
    commentingLine.value = line
    commentingPath.value = path
    commentingTrigger.value = trigger
    replyingKey.value = null
    void nextTick(focusComposer)
  }
  function closeComposer(): void {
    const trigger = commentingTrigger.value
    commentingLine.value = null
    commentingPath.value = null
    commentingTrigger.value = null
    void nextTick(() => {
      if (trigger instanceof HTMLElement && trigger.isConnected) trigger.focus()
    })
  }
  function openReply(line: DiffLine): void {
    if (commentActionsDisabled.value) return
    actionError.value = null
    replyingKey.value = lineKey(line)
    closeComposer()
  }
  function closeReply(): void { replyingKey.value = null }
  // see NGG-232 M4/M5: refuse with a stated reason instead of silently
  // discarding — no placeholder hash, no anchoring at a fabricated line 0.
  async function saveLineComment(path: string, line: DiffLine, body: string): Promise<void> {
    const reviewTabId = input.reviewTabId()
    const baseOid = input.baseOid()
    const headOid = input.headOid()
    const record = draftRecord.value
    if (!reviewTabId || !baseOid || !headOid) return
    if (commentActionsDisabled.value) { actionError.value = draftCopy.unavailable; return }
    const lineNumber = resolveLineNumber(line)
    if (lineNumber === null) {
      actionError.value = draftCopy.anchorUnavailable
      return
    }
    const side = resolveDiffSide(line)
    if (sessionOnly.value) {
      const saved = drafts.upsertSessionComment(reviewTabId, baseOid, headOid, {
        path,
        side,
        lineStart: lineNumber,
        lineEnd: lineNumber,
        anchorHeadOid: headOid,
        body,
      })
      if (saved === null) {
        actionError.value = draftRecord.value?.error ?? draftCopy.saveFailed
        return
      }
      actionError.value = null
      clearSubmittedComposer(path, line, body)
      closeReply()
      return
    }
    let contextHash: string | null
    try {
      contextHash = await drafts.resolveAnchorContextHash(reviewTabId, path, side, lineNumber, baseOid, headOid)
    } catch {
      // see NGG-232 round3: a thrown error is a real backend failure, distinct
      // from the structural "cannot anchor yet" null case below.
      actionError.value = draftCopy.anchorCheckFailed
      return
    }
    if (drafts.records[reviewTabId] !== record || input.reviewTabId() !== reviewTabId
      || input.baseOid() !== baseOid || input.headOid() !== headOid) return
    if (contextHash === null) {
      actionError.value = draftCopy.anchorUnavailable
      return
    }
    const saved = drafts.upsertComment(reviewTabId, baseOid, headOid, contextHash, {
      path,
      side,
      lineStart: lineNumber,
      lineEnd: lineNumber,
      anchorHeadOid: headOid,
      body,
    })
    if (saved === null) {
      actionError.value = draftsUnavailable.value ? (draftRecord.value?.error ?? draftCopy.unavailable) : draftCopy.saveFailed
      return
    }
    actionError.value = null
    clearSubmittedComposer(path, line, body)
    closeReply()
  }
  function saveActiveComposerComment(body: string): void {
    const line = commentingLine.value
    const path = commentingPath.value
    if (line === null || path === null) return
    void saveLineComment(path, line, body)
  }
  async function removeLineComment(commentId: string): Promise<void> {
    const reviewTabId = input.reviewTabId()
    if (!reviewTabId || commentActionsDisabled.value) return
    const removed = await drafts.removeComment(reviewTabId, commentId)
    actionError.value = removed ? null : draftCopy.deleteFailed
  }
  function startEditComment(commentId: string): void {
    if (commentActionsDisabled.value) return
    editingCommentId.value = commentId
  }
  function cancelEditComment(): void { editingCommentId.value = null }
  function saveEditComment(commentId: string, body: string): void {
    const reviewTabId = input.reviewTabId()
    if (!reviewTabId || commentActionsDisabled.value) return
    drafts.updateCommentBody(reviewTabId, commentId, body)
    editingCommentId.value = null
  }

  return {
    commentingLine,
    commentingPath,
    replyingKey,
    editingCommentId,
    actionError,
    prAuthor: computed(() => input.prAuthor()),
    draftRecord,
    draftsUnavailable,
    draftsResolving,
    draftsSaving,
    draftLocked,
    commentActionsDisabled,
    lineKey,
    commentLineLabel,
    commentActionTitle,
    commentAffordanceLabel,
    commentsFor,
    publishedThreadFor,
    activeComposerMatches,
    lineHasExpandedContent,
    openComposer,
    closeComposer,
    discardComposer,
    composerBody,
    setComposerBody,
    openReply,
    closeReply,
    saveLineComment,
    saveActiveComposerComment,
    removeLineComment,
    startEditComment,
    cancelEditComment,
    saveEditComment,
  }
}
