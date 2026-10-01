import { commands } from '@/types/generated/bindings'
import {
  REVIEW_DETAIL_PANE_COPY,
  REVIEW_MARK_LIMITS,
} from '@/constants/reviewDetailPane'
import type {
  Result,
  IpcError,
  ReviewAnalysisScope,
  ReviewMark,
  ReviewMarkRequest,
  ReviewMarkSet,
  WorkspaceReview,
} from '@/types/generated/bindings'

const encoder = new TextEncoder()

function boundedText(value: unknown, maxBytes: number): value is string {
  return typeof value === 'string' && value.length > 0 && encoder.encode(value).length <= maxBytes
}

function mark(value: unknown): value is ReviewMark {
  if (typeof value !== 'object' || value === null) return false
  const fields = value as Record<string, unknown>
  if (!boundedText(fields.headOid, REVIEW_MARK_LIMITS.maxHeadOidBytes)) return false
  if (fields.contentAnchor !== null && (typeof fields.contentAnchor !== 'string'
    || fields.contentAnchor.length !== REVIEW_MARK_LIMITS.contentAnchorHexLength
    || !REVIEW_MARK_LIMITS.contentAnchorPattern.test(fields.contentAnchor))) return false
  const node = fields.nodeId
  if (typeof node !== 'object' || node === null) return false
  const id = node as Record<string, unknown>
  if (!boundedText(id.fileId, REVIEW_MARK_LIMITS.maxNodeIdBytes)) return false
  return id.kind === 'file' || id.kind === 'section' && boundedText(id.sectionId, REVIEW_MARK_LIMITS.maxNodeIdBytes)
}

function requireReviewMarks(result: Result<ReviewMarkSet, IpcError>, currentHead: string): ReviewMarkSet {
  if (result.status === 'error') throw new Error(result.error.message)
  const marks: unknown = result.data
  if (typeof marks !== 'object' || marks === null) throw new Error(REVIEW_DETAIL_PANE_COPY.markFailed)
  const fields = marks as Record<string, unknown>
  if (!Array.isArray(fields.current) || !Array.isArray(fields.olderHead)
    || fields.current.length + fields.olderHead.length > REVIEW_MARK_LIMITS.maxItems
    || !fields.current.every((value: unknown) => mark(value) && value.headOid === currentHead)
    || !fields.olderHead.every((value: unknown) => mark(value) && value.headOid !== currentHead)) {
    throw new Error(REVIEW_DETAIL_PANE_COPY.markFailed)
  }
  return result.data
}

export async function listReviewMarks(review: WorkspaceReview, scope: ReviewAnalysisScope): Promise<ReviewMarkSet> {
  return requireReviewMarks(await commands.listReviewMarks(review, scope), scope.headOid)
}

export async function setReviewMark(request: ReviewMarkRequest): Promise<ReviewMarkSet> {
  return requireReviewMarks(await commands.setReviewMark(request), request.scope.headOid)
}

export async function clearReviewMark(request: ReviewMarkRequest): Promise<ReviewMarkSet> {
  return requireReviewMarks(await commands.clearReviewMark(request), request.scope.headOid)
}
