import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { isTransientBusy, toIpcError } from '@/utils/ipcError'
import { Channel } from '@tauri-apps/api/core'
import { commands, commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type { Superseded } from '@/utils/superseded'
import { REVIEW_ANALYSIS_COPY, REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS, REVIEW_NODE_EXPANSION_BATCH_LIMIT, REVIEW_READ_BUSY_BACKOFF_MS, REVIEW_READ_BUSY_MAX_ATTEMPTS, REVIEW_READ_BUSY_RETRY_MULTIPLIER } from '@/constants/reviewAnalysis'
import { IPC_CONTRACT_COPY, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import type {
  InboxRanking,
  JobId,
  DiffFile,
  ReviewAnalysisManifest,
  ReviewAnalysisPage,
  ReviewAnalysisScope,
  ReviewRepositoryProgress,
  ReviewDensity,
  ReviewNodeExpansion,
  ReviewNodeId,
  SetReviewDensityRequest,
  SetReviewNodeExpandedRequest,
  SetReviewNodesExpandedRequest,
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

function sameNode(left: ReviewNodeId, right: ReviewNodeId): boolean {
  if (left.kind !== right.kind || left.fileId !== right.fileId) return false
  return left.kind === 'file' || right.kind === 'section' && left.sectionId === right.sectionId
}

function scope(value: unknown): value is ReviewAnalysisScope {
  return fields(value) && text(value.providerAccountId) && text(value.providerRepositoryId)
    && text(value.pullRequestId) && text(value.baseOid) && text(value.headOid)
}

function manifest(value: unknown): value is ReviewAnalysisManifest {
  return fields(value) && scope(value.scope) && text(value.generation) && typeof value.intent === 'string'
    && typeof value.summary === 'string' && Array.isArray(value.stackIds)
    && Array.isArray(value.fileIds) && Array.isArray(value.fileTreeStackIds)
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

async function withTransientReviewRead<T>(read: () => Promise<T>, wait?: () => boolean): Promise<T> {
  for (let attempt = 1; ; attempt += 1) {
    if (wait !== undefined && !wait()) {
      throw new ReviewAnalysisApiError({ code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: IPC_CONTRACT_COPY.waitAbandoned })
    }
    try {
      return await read()
    } catch (reason: unknown) {
      if (!isTransientBusy(reason) || wait === undefined && attempt === REVIEW_READ_BUSY_MAX_ATTEMPTS) throw reason
      const delayAttempt = Math.min(attempt, REVIEW_READ_BUSY_MAX_ATTEMPTS - 1)
      await new Promise<void>(resolve => { setTimeout(resolve, REVIEW_READ_BUSY_BACKOFF_MS * REVIEW_READ_BUSY_RETRY_MULTIPLIER ** (delayAttempt - 1)) })
    }
  }
}

function requestError(reason: unknown): ReviewAnalysisApiError {
  if (reason instanceof ReviewAnalysisApiError) return reason
  if (reason instanceof IpcApiError) return new ReviewAnalysisApiError(reason.ipcError)
  return new ReviewAnalysisApiError(toIpcError(reason, REVIEW_ANALYSIS_COPY.connectionFailed))
}

async function withRequestDeadline<T>(request: () => Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined
  const deadline = new Promise<never>((_resolve, reject) => {
    timer = setTimeout(() => {
      reject(new ReviewAnalysisApiError({ code: 'transport', message: REVIEW_ANALYSIS_COPY.progressLost }))
    }, REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
  })
  try {
    return await Promise.race([request(), deadline])
  } catch (reason: unknown) {
    throw requestError(reason)
  } finally {
    if (timer !== undefined) clearTimeout(timer)
  }
}

async function withProgressDeadline<T>(
  request: (progress: Channel<ReviewRepositoryProgress>) => Promise<T>,
  onProgress: (progress: ReviewRepositoryProgress) => void,
): Promise<T> {
  const progress = new Channel<ReviewRepositoryProgress>()
  let timer: ReturnType<typeof setTimeout> | undefined
  let expired = false
  let rejectDeadline!: (reason: ReviewAnalysisApiError) => void
  const deadline = new Promise<never>((_resolve, reject) => { rejectDeadline = reject })
  const arm = (): void => {
    if (timer !== undefined) clearTimeout(timer)
    timer = setTimeout(() => {
      expired = true
      rejectDeadline(new ReviewAnalysisApiError({ code: 'transport', message: REVIEW_ANALYSIS_COPY.progressLost }))
    }, REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
  }
  progress.onmessage = (update) => {
    if (expired) return
    onProgress(update)
    arm()
  }
  arm()
  try {
    return await Promise.race([request(progress), deadline])
  } catch (reason: unknown) {
    throw requestError(reason)
  } finally {
    expired = true
    if (timer !== undefined) clearTimeout(timer)
  }
}

function validated<T>(value: unknown, guard: (candidate: unknown) => candidate is T): T {
  if (!guard(value)) throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
  return value
}

export async function analyzePullRequest(
  review: WorkspaceReview,
  onProgress: (progress: ReviewRepositoryProgress) => void,
): Promise<ReviewAnalysisManifest | null> {
  const value = await withProgressDeadline(progress => commands.analyzePullRequest(review, progress), onProgress)
  const result = unwrapIpc(value, ReviewAnalysisApiError)
  return result === null ? null : validated(result, manifest)
}

export async function getReviewAnalysisManifest(
  review: WorkspaceReview,
  onProgress: (progress: ReviewRepositoryProgress) => void,
): Promise<ReviewAnalysisManifest | null> {
  const value = await withTransientReviewRead(async () => unwrapIpc(
    await withProgressDeadline(progress => commands.getReviewAnalysisManifest(review, progress), onProgress),
    ReviewAnalysisApiError,
  ))
  return value === null ? null : validated(value, manifest)
}

export async function getReviewAnalysisPage(
  review: WorkspaceReview,
  ordinal: number,
  onProgress: (progress: ReviewRepositoryProgress) => void = () => {},
  wait?: () => boolean,
): Promise<ReviewAnalysisPage | null> {
  return withTransientReviewRead(async () => unwrapIpc(
    await withProgressDeadline(progress => commands.getReviewAnalysisPage(review, ordinal, progress), onProgress),
    ReviewAnalysisApiError,
  ), wait)
}

export async function getReviewPrecomputeProgress(review: WorkspaceReview, headOid: string): Promise<ReviewRepositoryProgress | null> {
  return withTransientReviewRead(async () => unwrapIpc(
    await withRequestDeadline(() => commands.getReviewPrecomputeProgress(review, headOid)), ReviewAnalysisApiError))
}

export async function getReviewDensity(providerAccountId: string): Promise<ReviewDensity | null> {
  const value = await withTransientReviewRead(async () => unwrapIpc(
    await withRequestDeadline(() => commands.getReviewDensity(providerAccountId)), ReviewAnalysisApiError))
  return value === null ? null : validated(value, density)
}

export async function setReviewDensity(request: SetReviewDensityRequest): Promise<ReviewDensity> {
  return validated(unwrapIpc(await withRequestDeadline(() => commands.setReviewDensity(request)), ReviewAnalysisApiError), density)
}

export async function getReviewNodeExpansions(scope: ReviewAnalysisScope, ordinal: number, wait?: () => boolean): Promise<ReviewNodeId[] | null> {
  const value = await withTransientReviewRead(async () => unwrapIpc(
    await withRequestDeadline(() => commands.getReviewNodeExpansions(scope, ordinal)), ReviewAnalysisApiError), wait)
  return value === null ? null : validated(value, (candidate): candidate is ReviewNodeId[] => Array.isArray(candidate) && candidate.every(node))
}

export async function setReviewNodeExpanded(request: SetReviewNodeExpandedRequest): Promise<ReviewNodeExpansion> {
  return validated(unwrapIpc(await withRequestDeadline(() => commands.setReviewNodeExpanded(request)), ReviewAnalysisApiError),
    (candidate): candidate is ReviewNodeExpansion => fields(candidate) && node(candidate.nodeId) && typeof candidate.expanded === 'boolean')
}

export async function setReviewNodesExpanded(request: SetReviewNodesExpandedRequest): Promise<ReviewNodeExpansion[]> {
  if (request.nodeIds.length === 0 || request.nodeIds.length > REVIEW_NODE_EXPANSION_BATCH_LIMIT) {
    throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
  }
  const value = unwrapIpc(await withRequestDeadline(() => commands.setReviewNodesExpanded(request)), ReviewAnalysisApiError)
  return validated(value, (candidate): candidate is ReviewNodeExpansion[] => Array.isArray(candidate)
    && candidate.length === request.nodeIds.length
    && candidate.every((entry, index) => fields(entry) && node(entry.nodeId)
      && sameNode(entry.nodeId, request.nodeIds[index]!)
      && entry.expanded === request.expanded))
}

export async function rankPullRequestInbox(): Promise<InboxRanking> {
  return validated(unwrapIpc(await withRequestDeadline(() => commands.rankPullRequestInbox()), ReviewAnalysisApiError), ranking)
}

export async function getReviewFileDiff(scope: ReviewAnalysisScope, fileId: string, job: JobId, owner: object): Promise<DiffFile | null | Superseded> {
  return withTransientReviewRead(async () => {
    const result = await withRequestDeadline(() => commandsForOwner(owner).getReviewFileDiff(scope, fileId, job))
    if (isSuperseded(result)) return result
    const value = unwrapIpc(result, ReviewAnalysisApiError)
    return value === null ? null : validated(value, exactDiff)
  })
}
