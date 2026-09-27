import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { Channel } from '@tauri-apps/api/core'
import { commands } from '@/types/generated/bindings'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import type {
  InboxRanking,
  JobId,
  DiffFile,
  ReviewAnalysis,
  ReviewAnalysisScope,
  ReviewRepositoryProgress,
  ReviewDensity,
  ReviewNodeId,
  SetReviewDensityRequest,
  SetReviewNodeExpandedRequest,
  WorkspaceReview,
} from '@/types/generated/bindings'

type Fields = Record<string, unknown>

function fields(value: unknown): value is Fields {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function text(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0
}

function density(value: unknown): value is ReviewDensity {
  return value === '0.1x' || value === '1x' || value === '10x'
}

function node(value: unknown): value is ReviewNodeId {
  return fields(value) && (value.kind === 'file' && text(value.fileId)
    || value.kind === 'section' && text(value.fileId) && text(value.sectionId))
}

function scope(value: unknown): value is ReviewAnalysisScope {
  return fields(value) && text(value.providerAccountId) && text(value.providerRepositoryId)
    && text(value.pullRequestId) && text(value.baseOid) && text(value.headOid)
}

function analysis(value: unknown): value is ReviewAnalysis {
  return fields(value) && scope(value.scope) && typeof value.intent === 'string'
    && typeof value.summary === 'string' && Array.isArray(value.stacks)
    && Array.isArray(value.files) && Array.isArray(value.fileTree)
    && typeof value.relationsTruncated === 'boolean'
}

function inboxRow(value: unknown): boolean {
  return fields(value) && text(value.connectionId) && text(value.providerAccountId)
    && text(value.repositoryRemoteId) && fields(value.pullRequest)
    && text(value.pullRequest.remotePullRequestId) && Number.isSafeInteger(value.pullRequest.number)
}

function scoreComponent(value: unknown): boolean {
  if (!fields(value) || !fields(value.value) || !Number.isSafeInteger(value.weight)
    || !Number.isSafeInteger(value.contribution)) return false
  const signal = value.signal
  if (signal !== 'reviewRequestedFromMe' && signal !== 'mentionedMe' && signal !== 'ciUrgency'
    && signal !== 'draft' && signal !== 'ageDays' && signal !== 'diffSizeBucket'
    && signal !== 'configuredTeammateAuthor') return false
  return value.value.kind === 'unavailable'
    || value.value.kind === 'available' && Number.isSafeInteger(value.value.rawValue)
}

function rankedRow(value: unknown): boolean {
  return fields(value) && inboxRow(value.row) && Number.isSafeInteger(value.rankScore)
    && Array.isArray(value.scoreBreakdown) && value.scoreBreakdown.length === 7
    && value.scoreBreakdown.every(scoreComponent)
    && new Set(value.scoreBreakdown.map((component) => fields(component) ? component.signal : null)).size === 7
}

function ranking(value: unknown): value is InboxRanking {
  return fields(value) && Number.isSafeInteger(value.policyVersion)
    && Number.isSafeInteger(value.evaluatedAt) && Array.isArray(value.rows) && value.rows.every(rankedRow)
    && Array.isArray(value.accounts) && typeof value.truncated === 'boolean'
}

function exactDiffContext(value: unknown): boolean {
  return fields(value) && fields(value.target) && value.target.kind === 'treeToTree'
    && text(value.target.oldSha) && text(value.target.newSha)
}

function exactDiff(value: unknown): value is DiffFile {
  return fields(value) && Array.isArray(value.hunks)
    && (value.context === null ? text(value.contextUnavailableReason) : exactDiffContext(value.context))
}

export class ReviewAnalysisApiError extends IpcApiError {}

function validated<T>(value: unknown, guard: (candidate: unknown) => candidate is T): T {
  if (!guard(value)) throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
  return value
}

export async function analyzePullRequest(
  review: WorkspaceReview,
  onProgress: (progress: ReviewRepositoryProgress) => void,
): Promise<ReviewAnalysis> {
  const progress = new Channel<ReviewRepositoryProgress>()
  progress.onmessage = onProgress
  return validated(unwrapIpc(await commands.analyzePullRequest(review, progress), ReviewAnalysisApiError), analysis)
}

export async function getReviewAnalysis(
  review: WorkspaceReview,
  onProgress: (progress: ReviewRepositoryProgress) => void,
): Promise<ReviewAnalysis | null> {
  const progress = new Channel<ReviewRepositoryProgress>()
  progress.onmessage = onProgress
  const value = unwrapIpc(await commands.getReviewAnalysis(review, progress), ReviewAnalysisApiError)
  return value === null ? null : validated(value, analysis)
}

export async function getReviewDensity(providerAccountId: string): Promise<ReviewDensity | null> {
  const value = unwrapIpc(await commands.getReviewDensity(providerAccountId), ReviewAnalysisApiError)
  return value === null ? null : validated(value, density)
}

export async function setReviewDensity(request: SetReviewDensityRequest): Promise<ReviewDensity> {
  return validated(unwrapIpc(await commands.setReviewDensity(request), ReviewAnalysisApiError), density)
}

export async function getReviewNodeExpansions(scope: ReviewAnalysisScope): Promise<ReviewNodeId[] | null> {
  const value = unwrapIpc(await commands.getReviewNodeExpansions(scope), ReviewAnalysisApiError)
  return value === null ? null : validated(value, (candidate): candidate is ReviewNodeId[] => Array.isArray(candidate) && candidate.every(node))
}

export async function setReviewNodeExpanded(request: SetReviewNodeExpandedRequest): Promise<ReviewNodeId[]> {
  return validated(unwrapIpc(await commands.setReviewNodeExpanded(request), ReviewAnalysisApiError), (candidate): candidate is ReviewNodeId[] => Array.isArray(candidate) && candidate.every(node))
}

export async function rankPullRequestInbox(): Promise<InboxRanking> {
  return validated(unwrapIpc(await commands.rankPullRequestInbox(), ReviewAnalysisApiError), ranking)
}

export async function getReviewFileDiff(scope: ReviewAnalysisScope, fileId: string, job: JobId): Promise<DiffFile | null> {
  const value = unwrapIpc(await commands.getReviewFileDiff(scope, fileId, job), ReviewAnalysisApiError)
  return value === null ? null : validated(value, exactDiff)
}
