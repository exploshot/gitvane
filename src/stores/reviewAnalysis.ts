import { isCredentialPending } from '@/utils/transientErrors'
import { isSuperseded } from '@/utils/superseded'
import { defineStore } from 'pinia'
import { markRaw, toRaw, watch } from 'vue'
import type { Ref } from 'vue'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import type { OwnershipGaps } from '@/api/ownershipGaps'
import { REVIEW_REPOSITORY_NOT_FOUND, REVIEW_REPOSITORY_NOT_IN_SESSION, REVIEW_REPOSITORY_PATH_UNAVAILABLE, REVIEW_REPOSITORY_UNAVAILABLE, reviewRepositoryUnavailableMessageKey } from '@/constants/reviewRepository'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { clearCredentialStoreCooldown } from '@/api/credentialStore'

import { errorMessage, ipcErrorCode, isJobCancelled, isJobSuperseded, isNonFailureOperation, isPendingOperation, isTransientBusy } from '@/utils/ipcError'
import { ephemeralJobId } from '@/utils/jobId'
import { useMessagesStore } from '@/stores/messages'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import {
  analyzePullRequest,
  getReviewAnalysisManifest,
  getReviewAnalysisPage,
  getReviewDensity,
  getReviewFileDiff,
  getReviewNodeExpansions,
  getReviewPrecomputeProgress,
  setReviewDensity,
  setReviewNodeExpanded,
  setReviewNodesExpanded,
} from '@/api/reviewAnalysis'
import { ReviewAnalysisApiError } from '@/api/reviewAnalysis'
import { providerReviewTaskKey, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_PERCENT, BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { useProvidersStore } from '@/stores/providers'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_RECOVERY_COPY,
  REVIEW_CONSTELLATION_COPY,
  REVIEW_REPOSITORY_PHASE_COPY,
  REVIEW_REPOSITORY_REFUSAL_COPY,
  REVIEW_REPOSITORY_RECOVERY_COPY,
  REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY,
  REVIEW_CAPTURE_COPY,
  REVIEW_CAPTURE_REFUSAL_FIELDS,
  REVIEW_CAPTURE_REFUSAL_KIND,
  REVIEW_CAPTURE_SYNC_REFUSALS,
  REVIEW_FAILURE_TOAST_PREFIX,
  REVIEW_PROVIDER_ERROR_CODE,
  REVIEW_PAGE_WINDOW_RADIUS,
  REVIEW_PRECOMPUTE_POLL_MS,
  REVIEW_HEAD_RESTART_LIMIT,
  REVIEW_PAGE_PROGRESS_TOTAL,
  REVIEW_PROGRESS_PHASES,
  reviewTaskProgress,
  reviewProgressTaskDetail,
} from '@/constants/reviewAnalysis'
import type { ReviewCaptureRefusal } from '@/constants/reviewAnalysis'
import type {
  IpcReviewRepositoryRefusal,
  ReviewRepositoryPhase,
  ReviewRepositoryProgress,
  JobId,
  ReviewAnalysis,
  ReviewAnalysisManifest,
  ReviewAnalysisPage,
  DiffFile,
  ReviewAnchor,
  ReviewAnalysisScope,
  ReviewDensity,
  ReviewNodeId,
  SetReviewDensityRequest,
  SetReviewNodeExpandedRequest,
  SetReviewNodesExpandedRequest,
  WorkspaceReview,
} from '@/types/generated/bindings'

export const REVIEW_DEFAULT_DENSITY: ReviewDensity = '1x'
const REVIEW_DIFF_QUERY_PREFIX = 'review-card-diff:'
export const REVIEW_FAILURE_SOURCE = {
  analysis: 'analysis',
  preferences: 'preferences',
  density: 'density',
  fileDiff: 'fileDiff',
  page: 'page',
  expansion: 'expansion',
} as const
export const REVIEW_PAGE_PIN_LIMIT = 1
export const REVIEW_RECORD_LIMIT = 8
const REVIEW_PAGE_CONCURRENCY = REVIEW_PAGE_WINDOW_RADIUS * 2 + 1
function monotonicReviewProgress(
  previous: ReviewRepositoryProgress | null,
  next: ReviewRepositoryProgress,
): ReviewRepositoryProgress | null {
  if (previous === null) return next
  if (REVIEW_PROGRESS_PHASES.indexOf(next.phase) < REVIEW_PROGRESS_PHASES.indexOf(previous.phase)) return null
  if (next.phase !== previous.phase) return next
  if (next.filesDone != null && previous.filesDone != null && next.filesDone < previous.filesDone) return null
  if (next.stacksDone != null && previous.stacksDone != null && next.stacksDone < previous.stacksDone) return null
  if (next.stacksPersisted != null && previous.stacksPersisted != null && next.stacksPersisted < previous.stacksPersisted) return null
  return {
    ...next,
    stage: next.stage ?? previous.stage,
    filesDone: next.filesDone ?? previous.filesDone,
    filesTotal: next.filesTotal ?? previous.filesTotal,
    stacksDone: next.stacksDone ?? previous.stacksDone,
    stacksTotal: next.stacksTotal ?? previous.stacksTotal,
    stacksPersisted: next.stacksPersisted ?? previous.stacksPersisted,
  }
}
export type ReviewAnalysisRecovery = 'syncAndRetry' | 'linkLocalRepository'
export type ReviewPageRecovery = 'retry' | 'reanalyze' | ReviewAnalysisRecovery

export interface ReviewAnalysisRecoveryHandlers {
  linkLocalRepository: () => Promise<boolean | void>
  syncAndRetry: (deferAnalysis?: boolean) => Promise<boolean | void>
}

function pageRecovery(reason: unknown): ReviewPageRecovery {
  const recovery = reviewAnalysisMessage(reason).recovery
  if (recovery !== null) return recovery
  if (!(reason instanceof ReviewAnalysisApiError)) return 'reanalyze'
  const code = reason.ipcError.code
  return code === 'transport' || code === REVIEW_PROVIDER_ERROR_CODE || isTransientBusy(reason)
    ? 'retry' : 'reanalyze'
}

export interface ReviewAnalysisFailure {
  message: string
  recovery: ReviewAnalysisRecovery | null
}

type ReviewAnalysisLocalFailureKind = 'anchorScopeMismatch' | 'anchorDiffMissing' | 'anchorTargetMismatch' | 'headRestartLimit'

class ReviewAnalysisLocalError extends Error {
  constructor(readonly kind: ReviewAnalysisLocalFailureKind) {
    super(REVIEW_ANALYSIS_COPY[kind])
  }
}

interface ReviewAnalysisFailureState extends ReviewAnalysisFailure {
  details: string
  code: string | undefined
  repositoryRefusal: IpcReviewRepositoryRefusal | null
  repositoryUnavailable: boolean
}

export interface ReviewFileDiffState {
  diff: DiffFile | null
  loading: boolean
  error: string | null
}

export interface ReviewAnalysisRecord {
  review: WorkspaceReview | null
  fileDiffs: Record<string, ReviewFileDiffState>
  analysis: ReviewAnalysis | null
  manifest: ReviewAnalysisManifest | null
  pages: Record<number, ReviewAnalysisPage>
  pageErrors: Record<number, string>
  pageErrorCodes: Record<number, string>
  pageErrorDetails: Record<number, string>
  pageRecoveries: Record<number, ReviewPageRecovery>
  pageWaiting: Record<number, boolean>
  pageLoading: Record<number, boolean>
  pageExpansions: Record<number, Set<string>>
  nodePages: Map<string, { ordinal: number; fileId: string }>
  pageFileIds: Map<number, Set<string>>
  filePageOrdinals: Map<string, number>
  pageTaskIds: Record<number, BackgroundTaskId>
  pageTaskOwnerKeys: Set<string>
  pageGeneration: number
  activeOrdinal: number
  pinnedOrdinals: number[]
  density: ReviewDensity
  savedDensity: ReviewDensity
  preferencesLoading: boolean
  loading: boolean
  analyzing: boolean
  headRestartCount: number
  phase: ReviewRepositoryPhase | null
  progress: ReviewRepositoryProgress | null
  repositoryRefusal: IpcReviewRepositoryRefusal | null
  repositoryUnavailable: boolean
  error: string | null
  errorDetails: string | null
  errorCode: string | null
  failures: Record<string, ReviewAnalysisFailureState>
  credentialWaitingSources: Set<string>
  recovery: ReviewAnalysisRecovery | null
}

interface ReviewAnalysisState {
  reviewViewMounted: boolean
  recoveryHandlers: ReviewAnalysisRecoveryHandlers | null
  visibleDiffFileIds: string[]
  fileDiffGeneration: number
  records: Record<string, ReviewAnalysisRecord>
  activeKey: string | null
  activeHeadOid: string | null
  activeReview: WorkspaceReview | null
  activeScopeKey: string | null
  transient: ReviewAnalysisRecord
  requestGeneration: number
  densityGeneration: number
  selectedDiff: DiffFile | null
  selectedDiffOrdinal: number | null
  selectedAnchor: ReviewAnchor | null
  diffError: string | null
  diffGeneration: number
  selectedDiffTaskId: BackgroundTaskId | null
  analysisTasks: Record<string, ReviewAnalysisTask>
  failureScopes: Record<string, { scopeKey: string | null }>
}

export interface ReviewAnalysisTask {
  taskId: BackgroundTaskId
  headOid: string | null
  promise: Promise<void>
  ready?: Promise<void>
}

function captureRefusal(reason: unknown): ReviewCaptureRefusal | null {
  if (!(reason instanceof ReviewAnalysisApiError)) return null
  const refusal: unknown = reason.ipcError.refusal
  if (typeof refusal !== 'object' || refusal === null) return null
  const fields = refusal as Record<string, unknown>
  if (fields[REVIEW_CAPTURE_REFUSAL_FIELDS.kind] !== REVIEW_CAPTURE_REFUSAL_KIND) return null
  const variant = fields[REVIEW_CAPTURE_REFUSAL_FIELDS.reason]
  if (typeof variant !== 'string') return null
  return Object.hasOwn(REVIEW_CAPTURE_COPY, variant) ? variant as ReviewCaptureRefusal : null
}

function headMoveRefusal(reason: unknown): boolean {
  const refusal = captureRefusal(reason)
  return refusal === 'headMoved' || refusal === 'fenceChangedDuringCapture'
}

function repositoryRefusal(reason: unknown): IpcReviewRepositoryRefusal | null {
  return reason instanceof ReviewAnalysisApiError && reason.ipcError.refusal?.kind === 'reviewRepository'
    ? reason.ipcError.refusal.reason
    : null
}

type ReviewAnalysisOperation = 'analysis' | 'read'

function repositoryUnavailable(reason: unknown, operation: ReviewAnalysisOperation): boolean {
  return reason instanceof ReviewAnalysisApiError && (reason.ipcError.code === REVIEW_REPOSITORY_NOT_IN_SESSION
    || reason.ipcError.code === REVIEW_REPOSITORY_PATH_UNAVAILABLE
    || operation === 'analysis' && reason.ipcError.code === REVIEW_REPOSITORY_NOT_FOUND)
}

export function reviewAnalysisMessage(reason: unknown, operation: ReviewAnalysisOperation = 'read'): ReviewAnalysisFailure {
  if (isPendingOperation(reason)) {
    return { message: CREDENTIAL_STORE_COPY.unavailable, recovery: null }
  }
  if (reason instanceof ReviewAnalysisLocalError) return { message: reason.message, recovery: null }
  if (repositoryUnavailable(reason, operation)) {
    return { message: REVIEW_REPOSITORY_UNAVAILABLE, recovery: 'linkLocalRepository' }
  }
  const preparationRefusal = repositoryRefusal(reason)
  if (preparationRefusal !== null) {
    const recoveryCopy = preparationRefusal.kind === 'overBudget'
      ? REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY
      : REVIEW_REPOSITORY_RECOVERY_COPY
    return {
      message: `${REVIEW_REPOSITORY_REFUSAL_COPY[preparationRefusal.kind]} ${recoveryCopy}`,
      recovery: 'linkLocalRepository',
    }
  }
  const refusal = captureRefusal(reason)
  if (refusal !== null) {
    const linkLocal = refusal === 'localRepositoryRequired' || refusal === 'localComparisonUnavailable'
      || refusal === 'inventoryProviderTruncated' || refusal === 'inventoryCursorRepeated'
      || refusal === 'inventoryCountMismatch'
    return {
      message: REVIEW_CAPTURE_COPY[refusal],
      recovery: linkLocal ? 'linkLocalRepository'
        : REVIEW_CAPTURE_SYNC_REFUSALS.includes(refusal) ? 'syncAndRetry' : null,
    }
  }
  if (reason instanceof ReviewAnalysisApiError) {
    const code = reason.ipcError.code
    const message = code === 'validation' ? REVIEW_ANALYSIS_COPY.invalidPayload
      : code === 'store' ? REVIEW_ANALYSIS_COPY.storageFailed
        : code === 'transport' ? REVIEW_ANALYSIS_COPY.connectionFailed
          : isTransientBusy(reason) ? REVIEW_ANALYSIS_COPY.busyFailed
            : code === REVIEW_PROVIDER_ERROR_CODE ? REVIEW_ANALYSIS_COPY.providerFailed : REVIEW_ANALYSIS_COPY.loadFailed
    return { message, recovery: null }
  }
  return { message: REVIEW_ANALYSIS_COPY.loadFailed, recovery: null }
}

function failureToastKey(review: WorkspaceReview, scopeKey: string | null, headOid: string | null): string {
  return `${REVIEW_FAILURE_TOAST_PREFIX}${JSON.stringify([
    review.connectionId, review.remoteId, review.fullPath, review.number, scopeKey ?? [null, headOid],
  ])}`
}

function failureMessageKey(review: WorkspaceReview, source: string, scopeKey: string | null,
  headOid: string | null): string {
  const base = failureToastKey(review, scopeKey, headOid)
  const [kind, subject] = JSON.parse(source) as [string, string | null]
  if (kind === REVIEW_FAILURE_SOURCE.analysis) return base
  if (kind === REVIEW_FAILURE_SOURCE.page) return `${base}:page:${subject}`
  if (kind === REVIEW_FAILURE_SOURCE.fileDiff) return `${base}:diff:${subject}`
  return `${base}:${source}`
}

export function reviewAnalysisFailureMessageKey(review: WorkspaceReview, scopeKey: string | null,
  headOid: string | null): string {
  return failureMessageKey(review, REVIEW_ANALYSIS_SOURCE, scopeKey, headOid)
}

type FailureToastUpdate =
  | { kind: 'failure'; review: WorkspaceReview; headOid: string | null; source?: string; retry: () => Promise<void> }
  | { kind: 'success'; review: WorkspaceReview; headOid: string | null; source?: string }
  | { kind: 'close'; review: WorkspaceReview }
  | { kind: 'switch'; review: WorkspaceReview }
  | { kind: 'mount' | 'deactivate' | 'unmount' }

function failureSource(kind: (typeof REVIEW_FAILURE_SOURCE)[keyof typeof REVIEW_FAILURE_SOURCE], id?: string): string {
  return JSON.stringify([kind, id])
}

export const REVIEW_ANALYSIS_SOURCE = failureSource(REVIEW_FAILURE_SOURCE.analysis)

function currentFailure(record: ReviewAnalysisRecord): ReviewAnalysisFailureState | undefined {
  const failures = Object.values(record.failures)
  const repositoryFailure = failures.find(failure => failure.repositoryUnavailable)
  return repositoryFailure ?? failures.at(-1)
}

function reportableFailure(record: ReviewAnalysisRecord): ReviewAnalysisFailureState | undefined {
  return Object.entries(record.failures).filter(([source, failure]) =>
    !Object.keys(record.pageErrors).some(ordinal => source === failureSource(REVIEW_FAILURE_SOURCE.page, ordinal))
    && !isCredentialPending(failure.code)).at(-1)?.[1]
}

function reportableFailedPages(record: ReviewAnalysisRecord): number[] {
  return Object.keys(record.pageErrors).map(Number)
    .filter(ordinal => !isCredentialPending(record.pageErrorCodes[ordinal]))
    .sort((left, right) => left - right)
}

function allowReanalyzedPageRetries(record: ReviewAnalysisRecord): void {
  for (const [ordinal, recovery] of Object.entries(record.pageRecoveries)) {
    if (recovery === 'reanalyze') record.pageRecoveries[Number(ordinal)] = 'retry'
  }
}

function recoveryPlan(record: ReviewAnalysisRecord): {
  pages: { ordinal: number; recovery: ReviewPageRecovery }[]
  link: boolean
  sync: boolean
  reanalyze: boolean
  action: ReviewAnalysisRecovery | null
} {
  const pages = reportableFailedPages(record).map(ordinal => ({ ordinal, recovery: record.pageRecoveries[ordinal] }))
  const recoveries = [...pages.map(page => page.recovery), ...Object.values(record.failures)
    .filter(failure => !isCredentialPending(failure.code)).map(failure => failure.recovery)]
  const link = recoveries.includes('linkLocalRepository')
  const sync = recoveries.includes('syncAndRetry')
  return { pages, link, sync, reanalyze: pages.some(page => page.recovery === 'reanalyze'),
    action: link ? 'linkLocalRepository' : sync ? 'syncAndRetry' : null }
}

function syncFailure(record: ReviewAnalysisRecord): void {
  const current = currentFailure(record)
  record.error = current?.message ?? null
  record.errorDetails = current?.details ?? null
  record.errorCode = current?.code ?? (record.credentialWaitingSources.size > 0 ? CREDENTIAL_STORE_PENDING_CODE : null)
  record.recovery = current?.recovery ?? null
  record.repositoryRefusal = current?.repositoryRefusal ?? null
  record.repositoryUnavailable = current?.repositoryUnavailable === true
}

function clearFailure(record: ReviewAnalysisRecord, source: string): boolean {
  const waiting = record.credentialWaitingSources.delete(source)
  if (!Object.hasOwn(record.failures, source) && !waiting) return false
  delete record.failures[source]
  syncFailure(record)
  return true
}

function fail(record: ReviewAnalysisRecord, reason: unknown, source: string, operation: ReviewAnalysisOperation = 'read'): void {
  if (isJobCancelled(reason) || isJobSuperseded(reason) || isSuperseded(reason)) return
  if (isPendingOperation(reason)) {
    record.credentialWaitingSources.add(source)
    syncFailure(record)
    return
  }
  record.credentialWaitingSources.delete(source)
  const failure = reviewAnalysisMessage(reason, operation)
  delete record.failures[source]
  record.failures[source] = {
    ...failure,
    details: errorMessage(reason, REVIEW_ANALYSIS_COPY.loadFailed),
    code: ipcErrorCode(reason) ?? 'ipc',
    repositoryRefusal: repositoryRefusal(reason),
    repositoryUnavailable: repositoryUnavailable(reason, operation),
  }
  syncFailure(record)
}

function failTarget(record: ReviewAnalysisRecord, reason: unknown, operation: ReviewAnalysisOperation = 'read'): void {
  if (isJobCancelled(reason) || isJobSuperseded(reason) || isSuperseded(reason)) return
  if (isPendingOperation(reason)) {
    fail(record, reason, failureSource(REVIEW_FAILURE_SOURCE.analysis), operation)
    return
  }
  record.phase = null
  record.analysis = null
  record.manifest = null
  fail(record, reason, failureSource(REVIEW_FAILURE_SOURCE.analysis), operation)
}

function reviewKey(review: WorkspaceReview, headOid: string | null): string {
  return JSON.stringify([review.connectionId, review.remoteId, review.number, headOid])
}

function sameReview(left: WorkspaceReview, right: WorkspaceReview): boolean {
  return left.connectionId === right.connectionId && left.remoteId === right.remoteId && left.number === right.number
}

export function reviewAnalysisScopeKey(scope: ReviewAnalysisScope): string {
  return JSON.stringify([
    scope.providerAccountId,
    scope.providerRepositoryId,
    scope.pullRequestId,
    scope.baseOid,
    scope.headOid,
  ])
}

function reviewScopeHeadOid(key: string): string {
  const values: unknown = JSON.parse(key)
  if (!Array.isArray(values) || typeof values[4] !== 'string') throw new RangeError(key)
  return values[4]
}

function sameReviewNode(left: ReviewNodeId, right: ReviewNodeId): boolean {
  return left.kind === right.kind && left.fileId === right.fileId
    && (left.kind === 'file' || right.kind === 'section' && left.sectionId === right.sectionId)
}

function reviewNodeKey(node: ReviewNodeId): string {
  return JSON.stringify(node.kind === 'file' ? [node.kind, node.fileId] : [node.kind, node.fileId, node.sectionId])
}

function emptyRecord(): ReviewAnalysisRecord {
  return {
    review: null,
    fileDiffs: {},
    analysis: null,
    manifest: null,
    pages: {},
    pageErrors: {},
    pageErrorCodes: {},
    pageErrorDetails: {},
    pageRecoveries: {},
    pageWaiting: {},
    pageLoading: {},
    pageExpansions: {},
    nodePages: markRaw(new Map()),
    pageFileIds: markRaw(new Map()),
    filePageOrdinals: markRaw(new Map()),
    pageTaskIds: {},
    pageTaskOwnerKeys: new Set(),
    pageGeneration: 0,
    activeOrdinal: 0,
    pinnedOrdinals: [],
    density: REVIEW_DEFAULT_DENSITY,
    savedDensity: REVIEW_DEFAULT_DENSITY,
    preferencesLoading: false,
    loading: false,
    analyzing: false,
    headRestartCount: 0,
    phase: null,
    progress: null,
    repositoryRefusal: null,
    repositoryUnavailable: false,
    error: null,
    errorDetails: null,
    errorCode: null,
    failures: {},
    credentialWaitingSources: new Set(),
    recovery: null,
  }
}

function assembledAnalysis(record: ReviewAnalysisRecord): ReviewAnalysis | null {
  const manifest = record.manifest
  if (manifest === null) return null
  const pages = Object.values(record.pages).sort((left, right) => left.ordinal - right.ordinal)
  const fileOrder = manifestFileOrder(manifest)
  const orderOf = (id: string): number => {
    const order = fileOrder.get(id)
    if (order === undefined) throw new RangeError(id)
    return order
  }
  return markRaw({
    schemaVersion: manifest.schemaVersion,
    scope: manifest.scope,
    intent: manifest.intent,
    summary: manifest.summary,
    confidence: manifest.confidence,
    orderRuleVersion: manifest.orderRuleVersion,
    orderRuleDigest: manifest.orderRuleDigest,
    relationsTruncated: manifest.relationsTruncated,
    stacks: pages.map(page => page.stack),
    files: pages.flatMap(page => page.files).sort((left, right) => orderOf(left.id) - orderOf(right.id)),
    fileTree: pages.map(page => page.fileTree),
    relations: pages.flatMap(page => page.relations),
  })
}

export function validManifest(value: ReviewAnalysisManifest | null): value is ReviewAnalysisManifest {
  if (typeof value !== 'object' || value === null || !Array.isArray(value.stackIds)
    || !Array.isArray(value.fileIds) || !Array.isArray(value.fileTreeStackIds)
    || value.pendingStackIds !== undefined && !Array.isArray(value.pendingStackIds)) return false
  const pendingStackIds = value.pendingStackIds ?? []
  const summaries = (value as ReviewAnalysisManifest & { stackSummaries?: ReadonlyArray<{ id: string; title: string; fileCount: number }> }).stackSummaries
  if (summaries !== undefined && (!Array.isArray(summaries)
    || summaries.length !== 0 && (summaries.length !== value.stackIds.length
      || summaries.some((summary, index) => summary === null || typeof summary !== 'object'
        || summary.id !== value.stackIds[index]
        || typeof summary.title !== 'string' || summary.title.length === 0
        || !Number.isSafeInteger(summary.fileCount) || summary.fileCount <= 0)
      || summaries.reduce((count, summary) => count + summary.fileCount, 0) !== value.fileIds.length))) return false
  const stackIds = new Set(value.stackIds)
  return typeof value === 'object' && value !== null && typeof value.generation === 'string'
    && value.generation.length > 0
    && stackIds.size === value.stackIds.length
    && new Set(value.fileIds).size === value.fileIds.length
    && (value.stackIds.length !== 0 || value.fileIds.length === 0)
    && value.fileTreeStackIds.length === value.stackIds.length
    && new Set(value.fileTreeStackIds).size === value.stackIds.length
    && value.fileTreeStackIds.every(id => stackIds.has(id))
    && typeof value.complete === 'boolean'
    && pendingStackIds.length <= value.stackIds.length
    && pendingStackIds.every((id, index) => id === value.stackIds[value.stackIds.length - pendingStackIds.length + index])
    && (!value.complete || pendingStackIds.length === 0)
    && typeof value.scope === 'object' && value.scope !== null && typeof value.scope.headOid === 'string'
}

const manifestFileOrders = new WeakMap<ReviewAnalysisManifest, Map<string, number>>()

function manifestFileOrder(manifest: ReviewAnalysisManifest): Map<string, number> {
  let order = manifestFileOrders.get(manifest)
  if (order === undefined) {
    order = new Map(manifest.fileIds.map((id, index) => [id, index]))
    manifestFileOrders.set(manifest, order)
  }
  return order
}

export function validPage(manifest: ReviewAnalysisManifest, ordinal: number, page: ReviewAnalysisPage): boolean {
  if (typeof page !== 'object' || page === null || !Array.isArray(page.stack?.fileIds)
    || !Array.isArray(page.files)) return false
  const stackFileIds = new Set(page.stack.fileIds)
  const manifestFileIds = manifestFileOrder(manifest)
  const summary = (manifest as ReviewAnalysisManifest & { stackSummaries?: ReadonlyArray<{ id: string; title: string; fileCount: number }> }).stackSummaries?.[ordinal]
  return typeof page === 'object' && page !== null && page.generation === manifest.generation
    && page.ordinal === ordinal && page.stack?.id === manifest.stackIds[ordinal]
    && page.fileTree?.stackId === page.stack.id
    && Array.isArray(page.fileTree.tree?.branches)
    && Array.isArray(page.relations)
    && page.nextOrdinal === (ordinal + 1 < manifest.stackIds.length ? ordinal + 1 : null)
    && page.files.length === page.stack.fileIds.length
    && (summary === undefined || summary.title === page.stack.title && summary.fileCount === page.files.length)
    && new Set(page.files.map(file => file.id)).size === page.files.length
    && stackFileIds.size === page.stack.fileIds.length
    && page.files.every(file => stackFileIds.has(file.id) && manifestFileIds.has(file.id))
}

function validPageCoverage(record: ReviewAnalysisRecord, ordinal: number, fileIds: Set<string>): boolean {
  const manifest = record.manifest
  if (manifest === null) return false
  const previous = record.pageFileIds.get(ordinal)
  if (previous !== undefined && (previous.size !== fileIds.size || [...fileIds].some(id => !previous.has(id)))) return false
  for (const id of fileIds) {
    const owner = record.filePageOrdinals.get(id)
    if (owner !== undefined && owner !== ordinal) return false
  }
  const newPage = previous === undefined
  return record.pageFileIds.size + Number(newPage) !== manifest.stackIds.length
    || record.filePageOrdinals.size + (newPage ? fileIds.size : 0) === manifest.fileIds.length
}

async function fetchManifest(review: WorkspaceReview, onProgress: (progress: ReviewRepositoryProgress) => void): Promise<ReviewAnalysisManifest | null> {
  const value = await getReviewAnalysisManifest(review, onProgress)
  if (value !== null && !validManifest(value)) throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
  return value
}

async function fetchReadyManifest(
  review: WorkspaceReview,
  headOid: string | null,
  onProgress: (progress: ReviewRepositoryProgress) => void,
  current: () => boolean,
  waitForUnknownHead: boolean,
): Promise<ReviewAnalysisManifest | null> {
  const initial = await fetchManifest(review, onProgress)
  if (initial !== null || headOid === null && !waitForUnknownHead) return initial
  while (current()) {
    if (headOid !== null) {
      const progress = await getReviewPrecomputeProgress(review, headOid)
      if (progress === null) return fetchManifest(review, onProgress)
      onProgress(progress)
    }
    await new Promise<void>(resolve => setTimeout(resolve, REVIEW_PRECOMPUTE_POLL_MS))
    if (!current()) return null
    const manifest = await fetchManifest(review, onProgress)
    if (manifest !== null) return manifest
  }
  return null
}

function needsFileDiff(state: ReviewFileDiffState | undefined): boolean {
  return state === undefined || !state.loading && state.diff === null && state.error === null
}

const densityWrites = new WeakMap<object, Promise<void>>()
const expansionWrites = new WeakMap<object, Promise<void>>()
const preferenceRequests = new WeakMap<ReviewAnalysisRecord, symbol>()
interface ReviewDiffRequest {
  scopeKey: string
  state: ReviewFileDiffState
  promise: Promise<ReviewFileDiffState>
  job: JobId | null
  onJob: Array<(job: JobId) => void>
}

const fileDiffQueues = new WeakMap<object, Promise<ReviewFileDiffState>>()
const fileDiffStoreIds = new WeakMap<object, number>()
let nextFileDiffStoreId = 0
const prefetchWorkers = new WeakMap<object, Promise<void>>()
const diffRequests = new WeakMap<object, Map<string, ReviewDiffRequest>>()
const pageGenerationReloads = new WeakMap<object, string>()
const failureRecoveryRequests = new WeakSet<object>()

function fileDiffStoreId(store: object): number {
  const existing = fileDiffStoreIds.get(store)
  if (existing !== undefined) return existing
  const id = ++nextFileDiffStoreId
  fileDiffStoreIds.set(store, id)
  return id
}

export const useReviewAnalysisStore = defineStore('reviewAnalysis', {
  state: (): ReviewAnalysisState => ({
    reviewViewMounted: false,
    recoveryHandlers: null,
    visibleDiffFileIds: [],
    fileDiffGeneration: 0,
    records: {},
    activeKey: null,
    activeHeadOid: null,
    activeReview: null,
    activeScopeKey: null,
    transient: emptyRecord(),
    requestGeneration: 0,
    densityGeneration: 0,
    selectedDiff: null,
    selectedDiffOrdinal: null,
    selectedAnchor: null,
    diffError: null,
    diffGeneration: 0,
    selectedDiffTaskId: null,
    analysisTasks: {},
    failureScopes: {},
  }),
  getters: {
    active(state): ReviewAnalysisRecord {
      return state.activeScopeKey === null ? state.transient : state.records[state.activeScopeKey] ?? state.transient
    },
  },
  actions: {
    async readOwnershipGaps(path: string, since: number, current: () => boolean,
      pathUnavailable: () => boolean): Promise<OwnershipGaps> {
      try {
        const response = await getOwnershipGaps(path, since)
        if (current()) {
          if (response.state === 'available' || response.state === 'absent') {
            useMessagesStore().dismissKey(`review-ownership:${path}`)
          } else if (response.state === 'readError' || response.state === 'repositoryUnavailable'
            || response.state === 'unavailable' && pathUnavailable()) this.reportOwnershipUnavailable(path, response.reason)
        }
        return response
      } catch (reason: unknown) {
        if (current() && !isJobSuperseded(reason)) this.reportOwnershipUnavailable(path, REVIEW_ANALYSIS_COPY.ownersUnavailable)
        throw reason
      }
    },
    bindOwnershipResult(path: () => string | null | undefined, result: Ref<OwnershipGaps | null>, available: () => boolean): () => void {
      return watch(result, response => {
        const repoPath = path()
        if (repoPath === null || repoPath === undefined || response === null) return
        if (response.state === 'unavailable' && !available()) this.reportOwnershipUnavailable(repoPath, response.reason)
      }, { flush: 'sync' })
    },
    setRecoveryHandlers(handlers: ReviewAnalysisRecoveryHandlers | null): void {
      this.recoveryHandlers = handlers === null ? null : markRaw(handlers)
      this.publishToastFailure({ kind: handlers === null ? 'unmount' : 'mount' })
    },
    async recoverFailure(): Promise<void> {
      const owner = toRaw(this)
      const review = this.activeReview
      const current = this.active
      if (review === null || failureRecoveryRequests.has(owner)
        || current.loading || current.analyzing || current.preferencesLoading
        || reportableFailure(current) === undefined && reportableFailedPages(current).length === 0) return
      const plan = recoveryPlan(current)
      const headOid = current.manifest?.scope.headOid ?? this.activeHeadOid
      failureRecoveryRequests.add(owner)
      try {
        const failure = reportableFailure(current)
        if (plan.action !== null) {
          const handlers = this.recoveryHandlers
          if (handlers === null) return
          const previousGeneration = this.requestGeneration
          const previousHeadOid = current.manifest?.scope.headOid
          if (plan.link) {
            if (await handlers.linkLocalRepository() === false) return
            if (this.active.manifest === null || this.active.failures[failureSource(REVIEW_FAILURE_SOURCE.analysis)] !== undefined) return
          }
          if (plan.sync && await handlers.syncAndRetry(plan.reanalyze) === false) return
          if (plan.reanalyze) await this.retryTrackedAnalysis(review, this.activeHeadOid, 0, true)
          if (this.active.manifest === null || this.active.failures[failureSource(REVIEW_FAILURE_SOURCE.analysis)] !== undefined) return
          if (this.requestGeneration !== previousGeneration && this.activeReview !== null
            && sameReview(this.activeReview, review) && this.active.manifest?.scope.headOid === previousHeadOid) {
            await this.requestFailedPages(plan.pages.map(page => page.ordinal), true, true)
          }
          return
        }
        if (failure?.code === CREDENTIAL_STORE_UNAVAILABLE_CODE) await clearCredentialStoreCooldown()
        if (failure !== undefined || current.manifest === null || plan.reanalyze) {
          const previousGeneration = this.requestGeneration
          const previousHeadOid = current.manifest?.scope.headOid
          await this.retryTrackedAnalysis(review, headOid, 0, plan.reanalyze)
          if (reportableFailure(this.active) === undefined && this.active.manifest?.scope.headOid === previousHeadOid
            && this.requestGeneration !== previousGeneration) {
            await this.requestFailedPages(plan.pages.map(page => page.ordinal), true, true)
          }
        } else {
          await this.requestFailedPages(plan.pages.map(page => page.ordinal), true)
        }
      } finally {
        failureRecoveryRequests.delete(owner)
      }
    },
    reportOwnershipUnavailable(path: string, reason: string): void {
      const messages = useMessagesStore()
      const key = `review-ownership:${path}`
      if (messages.items.some(item => item.key === key)) return
      messages.add({ key,
        identity: { kind: 'review-ownership', subject: path }, severity: 'warning',
        source: REVIEW_ANALYSIS_COPY.ownersTitle, text: REVIEW_ANALYSIS_COPY.ownersUnavailable,
        detail: reason })
    },
    publishToastFailure(update: FailureToastUpdate): void {
      if (update.kind === 'mount') this.reviewViewMounted = true
      if (update.kind === 'unmount') this.reviewViewMounted = false
      if (update.kind === 'mount' || update.kind === 'unmount' || update.kind === 'deactivate'
        || update.kind === 'close' || update.kind === 'switch') return
      const messages = useMessagesStore()
      const scopeKey = this.activeScopeKey
      if (update.kind === 'success') {
        if (scopeKey !== null && reviewScopeHeadOid(scopeKey) !== update.headOid) return
        const source = update.source ?? REVIEW_ANALYSIS_SOURCE
        const key = failureMessageKey(update.review, source, scopeKey, update.headOid)
        const keys = source === REVIEW_ANALYSIS_SOURCE && scopeKey !== null
          ? [key, failureMessageKey(update.review, source, null, update.headOid)] : [key]
        for (const failureKey of keys) {
          messages.dismissKey(failureKey)
          delete this.failureScopes[failureKey]
          if (source === REVIEW_ANALYSIS_SOURCE) useBackgroundTasksStore().resolveFailure({
            kind: 'review-analysis', repoPath: null,
            subject: `${update.review.fullPath}#${update.review.number}`, identityKey: failureKey,
          })
        }
        return
      }
      if (update.kind !== 'failure') return
      const review = this.activeReview
      if (review === null) return
      const record = this.active
      const headOid = record.manifest?.scope.headOid ?? this.activeHeadOid
      if (!sameReview(update.review, review)
        || scopeKey !== null && update.headOid !== null && reviewScopeHeadOid(scopeKey) !== update.headOid
        || this.activeKey !== reviewKey(review, update.headOid) && record.manifest?.scope.headOid !== update.headOid) return
      const source = update.source ?? failureSource(REVIEW_FAILURE_SOURCE.analysis)
      const [kind, subject] = JSON.parse(source) as [string, string | null]
      const keyHeadOid = scopeKey === null ? update.headOid : reviewScopeHeadOid(scopeKey)
      const key = failureMessageKey(review, source, scopeKey, keyHeadOid)
      const failure = record.failures[source]
      if (failure === undefined || isCredentialPending(failure.code)) return
      const pageRecovery = kind === REVIEW_FAILURE_SOURCE.page && subject !== null
        ? record.pageRecoveries[Number(subject)] : undefined
      const hasFailure = (): boolean => messages.items.some(item => item.key === key)
      const canRetry = (): boolean => this.reviewViewMounted && this.activeReview !== null && sameReview(this.activeReview, review)
        && !this.active.loading && !this.active.analyzing && !this.active.preferencesLoading
        && this.activeScopeKey === scopeKey
        && (this.activeKey === reviewKey(review, headOid) || this.active.manifest?.scope.headOid === headOid)
        && hasFailure() && !this.active.credentialWaitingSources.has(source)
      const canRecover = (recovery: ReviewAnalysisRecovery | null): boolean =>
        recovery === null || this.recoveryHandlers !== null
      const recoveryLabel = (recovery: ReviewAnalysisRecovery | null): string =>
        recovery === 'linkLocalRepository' ? REVIEW_ANALYSIS_COPY.linkLocalRepository
          : recovery === 'syncAndRetry' ? REVIEW_RECOVERY_COPY.syncAndRetry : REVIEW_ANALYSIS_COPY.retry
      const runRecovery = async (recovery: ReviewAnalysisRecovery | null): Promise<'not-required' | 'failed' | 'succeeded'> => {
        if (recovery === null) return 'not-required'
        if (this.recoveryHandlers === null) return 'failed'
        const result = recovery === 'linkLocalRepository'
          ? await this.recoveryHandlers.linkLocalRepository()
          : await this.recoveryHandlers.syncAndRetry(true)
        return result === false ? 'failed' : 'succeeded'
      }
      const action = kind === REVIEW_FAILURE_SOURCE.page && subject !== null ? {
        label: recoveryLabel(failure.recovery),
        identity: key,
        disabled: () => !canRetry()
          || !canRecover(failure.recovery),
        run: async () => {
          if (!canRetry()) return
          if (failure.recovery !== null) {
            await this.recoverFailure()
            return
          }
          const ordinal = Number(subject)
          if (this.active.manifest === null) await this.load(review, headOid, true)
          if (!canRetry() || this.active.manifest === null) return
          const recovery = await runRecovery(failure.recovery)
          if (recovery === 'failed') return
          if (recovery === 'succeeded') {
            if (!canRetry()) return
            if (this.active.manifest === null) await this.load(review, headOid, true)
            if (this.active.manifest !== null && canRetry()) await this.requestPage(ordinal, true, true)
            return
          }
          if ((this.active.pageRecoveries[ordinal] ?? pageRecovery) === 'reanalyze') {
            await this.retryTrackedAnalysis(review, headOid, 0, true)
            if (this.active.manifest !== null && canRetry()) await this.requestPage(ordinal, true, true)
          } else await this.requestPage(ordinal, true, true)
        },
      } : kind === REVIEW_FAILURE_SOURCE.fileDiff && subject !== null ? {
        label: recoveryLabel(failure.recovery),
        identity: key,
        disabled: () => !canRetry() || !canRecover(failure.recovery),
        run: async () => {
          if (!canRetry()) return
          if (await runRecovery(failure.recovery) === 'failed' || !canRetry()) return
          await update.retry()
        },
      } : kind === REVIEW_FAILURE_SOURCE.analysis ? {
        label: recoveryLabel(failure.recovery),
        identity: key,
        disabled: () => !canRetry() || !canRecover(failure.recovery),
        run: async () => {
          if (!canRetry()) return
          if (await runRecovery(failure.recovery) === 'failed' || !canRetry()) return
          if (failure.recovery === 'linkLocalRepository') return
          await this.retryTrackedAnalysis(review, headOid)
        },
      } : {
        label: recoveryLabel(failure.recovery),
        identity: key,
        disabled: () => !canRetry() || !canRecover(failure.recovery),
        run: async () => {
          if (!canRetry()) return
          if (await runRecovery(failure.recovery) === 'failed' || !canRetry()) return
          await update.retry()
        },
      }
      messages.add({ key, identity: { kind: 'review-analysis', subject: key },
        failure: { kind: 'review-analysis', code: failure.code,
          provider: review.connectionId, repository: review.fullPath },
        severity: 'error', source: REVIEW_ANALYSIS_COPY.title, text: failure.message,
        detail: failure.details, action,
        onDismiss: () => {
          record.failures = {}
          record.pageErrors = {}
          record.pageErrorCodes = {}
          record.pageErrorDetails = {}
          record.pageRecoveries = {}
          syncFailure(record)
          delete this.failureScopes[key]
        } }, { exhaustedTransient: kind === REVIEW_FAILURE_SOURCE.page })
      if (kind === REVIEW_FAILURE_SOURCE.analysis) useBackgroundTasksStore().recordFailure({
        kind: 'review-analysis', subject: `${review.fullPath}#${review.number}`, identityKey: key,
      }, failure.message, { available: canRetry, run: () => { void update.retry() } }, false, failure.code, false, key)
      this.failureScopes[key] = { scopeKey }
    },
    async requestFailedPages(ordinals: readonly number[], retry: boolean, refreshed = false): Promise<void> {
      let next = 0
      const worker = async (): Promise<void> => {
        for (;;) {
          const ordinal = ordinals[next]
          next += 1
          if (ordinal === undefined) return
          await this.requestPage(ordinal, retry, refreshed)
        }
      }
      await Promise.all(Array.from({ length: Math.min(REVIEW_PAGE_CONCURRENCY, ordinals.length) }, () => worker()))
    },
    analysisTask(ownerKey: string): ReviewAnalysisTask | undefined {
      return this.analysisTasks[ownerKey]
    },
    registerAnalysisTask(ownerKey: string, task: ReviewAnalysisTask): void {
      this.analysisTasks[ownerKey] = task
    },
    removeAnalysisTask(ownerKey: string, taskId: BackgroundTaskId): void {
      if (this.analysisTasks[ownerKey]?.taskId === taskId) delete this.analysisTasks[ownerKey]
    },
    updateAnalysisTaskHead(review: WorkspaceReview, headOid: string | null, restarted: boolean): void {
      const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === review.connectionId) ?? null
      const task = this.analysisTask(providerReviewTaskKey(review, account))
      if (task !== undefined) {
        task.headOid = headOid
        if (restarted) useBackgroundTasksStore().describe(task.taskId, REVIEW_ANALYSIS_COPY.headRestarted)
      }
    },
    recordHeadRestart(review: WorkspaceReview, headOid: string | null, count: number): void {
      this.active.headRestartCount = count
      this.updateAnalysisTaskHead(review, headOid, true)
    },
    async restartForNewHead(review: WorkspaceReview, headOid: string | null): Promise<void> {
      if (this.activeReview === null || !sameReview(this.activeReview, review)
        || headOid !== null && this.activeHeadOid === headOid) return
      const count = this.active.headRestartCount + 1
      const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === review.connectionId) ?? null
      const task = this.analysisTask(providerReviewTaskKey(review, account))
      this.recordHeadRestart(review, headOid, count)
      if (task !== undefined) await this.analyze(review, headOid, count)
      else await this.retryTrackedAnalysis(review, headOid, count)
    },
    async retryTrackedAnalysis(review: WorkspaceReview, headOid: string | null, initialHeadRestartCount = 0,
      replaceExisting = false): Promise<void> {
      const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === review.connectionId) ?? null
      const ownerKey = providerReviewTaskKey(review, account)
      const existing = this.analysisTask(ownerKey)
      if (!replaceExisting && existing?.headOid === headOid) { await existing.promise; return }
      const tasks = useBackgroundTasksStore()
      if (existing !== undefined) tasks.abandon(existing.taskId)
      const taskId = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'review-analysis', subject: `${review.fullPath}#${review.number}`,
        identityKey: ownerKey, detail: initialHeadRestartCount > 0 ? REVIEW_ANALYSIS_COPY.headRestarted : null })
      const promise = (async (): Promise<void> => {
        try {
          let resolveHeadChange!: () => void
          const headChanged = new Promise<void>(resolve => { resolveHeadChange = resolve })
          const stopHeadWatch = watch(() => this.analysisTask(ownerKey)?.headOid,
            nextHeadOid => { if (nextHeadOid !== headOid) resolveHeadChange() }, { flush: 'sync' })
          try {
            await Promise.race([this.analyze(review, headOid, initialHeadRestartCount), headChanged])
          } finally {
            stopHeadWatch()
          }
          const isCurrentTask = (): boolean => this.activeReview !== null && sameReview(this.activeReview, review)
            && this.analysisTask(ownerKey)?.taskId === taskId
            && this.activeHeadOid === this.analysisTask(ownerKey)?.headOid
          const pending = (): boolean => this.active.loading || this.active.analyzing || this.active.preferencesLoading
          if (isCurrentTask() && pending()) {
            await new Promise<void>(resolve => {
              const stop = watch(() => [this.active.loading, this.active.analyzing, this.active.preferencesLoading,
                this.activeReview, this.activeHeadOid] as const,
              () => { if (!isCurrentTask() || !pending()) { stop(); resolve() } }, { flush: 'post' })
              if (!isCurrentTask() || !pending()) { stop(); resolve() }
            })
          }
          if (this.activeReview === null || !sameReview(this.activeReview, review)
            || this.analysisTask(ownerKey)?.taskId !== taskId
            || this.activeHeadOid !== this.analysisTask(ownerKey)?.headOid) {
            tasks.abandon(taskId)
          } else {
            if (this.active.credentialWaitingSources.size > 0) { tasks.abandon(taskId); return }
            const analysisSource = failureSource(REVIEW_FAILURE_SOURCE.analysis)
            const failure = this.active.failures[analysisSource]
            if (failure !== undefined && !isCredentialPending(failure.code)) {
              const failureKey = failureMessageKey(review, analysisSource, this.activeScopeKey, this.activeHeadOid)
              tasks.abandon(taskId)
              tasks.recordFailure({ kind: 'review-analysis', subject: `${review.fullPath}#${review.number}`,
                identityKey: failureKey }, failure.message, {
                available: () => this.activeReview !== null && sameReview(this.activeReview, review),
                run: () => { void this.retryTrackedAnalysis(review, headOid) },
              }, false, failure.code, false, failureKey)
            } else tasks.settle(taskId)
          }
        } finally {
          this.removeAnalysisTask(ownerKey, taskId)
          if (tasks.tasks.some(task => task.id === taskId)) tasks.abandon(taskId)
        }
      })()
      this.registerAnalysisTask(ownerKey, { taskId, headOid, promise })
      await promise
    },
    invalidatePageRequests(record: ReviewAnalysisRecord): void {
      const tasks = useBackgroundTasksStore()
      for (const taskId of Object.values(record.pageTaskIds)) tasks.settleCancelled(taskId)
      record.pageTaskOwnerKeys.clear()
      record.pageTaskIds = {}
      record.pageLoading = {}
      record.pageGeneration += 1
    },
    invalidateFileDiffRequests(): void {
      this.fileDiffGeneration += 1
      const pending = diffRequests.get(toRaw(this))
      if (pending !== undefined) {
        for (const request of pending.values()) request.state.loading = false
        pending.clear()
      }
      this.visibleDiffFileIds = []
    },
    async ensureFileDiff(fileId: string, retry = false, onJob?: (job: JobId) => void): Promise<ReviewFileDiffState> {
      const record = this.active
      const analysis = record.analysis
      if (analysis === null) return { diff: null, loading: false, error: REVIEW_ANALYSIS_COPY.anchorDiffMissing }
      const scope = analysis.scope
      const scopeKey = reviewAnalysisScopeKey(scope)
      const key = JSON.stringify([scopeKey, fileId])
      const source = failureSource(REVIEW_FAILURE_SOURCE.fileDiff, fileId)
      let requests = diffRequests.get(toRaw(this))
      if (requests === undefined) {
        requests = new Map()
        diffRequests.set(toRaw(this), requests)
      }
      const pending = requests.get(key)
      if (pending !== undefined) {
        if (onJob !== undefined) {
          if (pending.job === null) pending.onJob.push(onJob)
          else onJob(pending.job)
        }
        return pending.promise
      }
      const cached = record.fileDiffs[fileId]
      if (cached !== undefined && (cached.diff !== null || !retry && cached.error !== null)) {
        if (cached.diff !== null) {
          clearFailure(record, source)
          if (record.review !== null) this.publishToastFailure({
            kind: 'success', review: record.review, headOid: scope.headOid, source,
          })
        }
        return cached
      }
      record.fileDiffs[fileId] = { diff: null, loading: true, error: null }
      const state = record.fileDiffs[fileId]
      const generation = this.fileDiffGeneration
      const current = (): boolean => generation === this.fileDiffGeneration && this.activeScopeKey === scopeKey
      const entry: ReviewDiffRequest = {
        scopeKey, state, promise: Promise.resolve(state), job: null, onJob: onJob === undefined ? [] : [onJob],
      }
      const fetch = async (): Promise<ReviewFileDiffState> => {
        try {
          if (!current()) return state
          const job = await ephemeralJobId(REVIEW_DIFF_QUERY_PREFIX, [
            scope.providerAccountId, scope.providerRepositoryId, scopeKey, fileId, fileDiffStoreId(toRaw(this)),
          ])
          if (!current()) return state
          entry.job = job
          for (const notify of entry.onJob) notify(job)
          entry.onJob = []
          const diff = await getReviewFileDiff(scope, fileId, job, toRaw(this))
          if (!current() || isSuperseded(diff)) return state
          if (diff === null) {
            const reason = new ReviewAnalysisLocalError('anchorDiffMissing')
            state.error = reason.message
            fail(record, reason, source)
            if (record.review !== null) this.publishToastFailure({ kind: 'failure', review: record.review,
              headOid: scope.headOid, source, retry: async () => { await this.ensureFileDiff(fileId, true) } })
          }
          else if (diff.context !== null && (diff.context.target.kind !== 'treeToTree'
            || diff.context.target.oldSha !== scope.baseOid || diff.context.target.newSha !== scope.headOid)) {
            const reason = new ReviewAnalysisLocalError('anchorTargetMismatch')
            state.error = reason.message
            fail(record, reason, source)
            if (record.review !== null) this.publishToastFailure({ kind: 'failure', review: record.review,
              headOid: scope.headOid, source, retry: async () => { await this.ensureFileDiff(fileId, true) } })
          } else {
            state.diff = diff
            clearFailure(record, source)
            if (record.review !== null) {
              this.publishToastFailure({ kind: 'success', review: record.review, headOid: scope.headOid, source })
            }
          }
        } catch (reason: unknown) {
          if (current() && !isJobSuperseded(reason) && !isJobCancelled(reason)) {
            state.error = isPendingOperation(reason) ? null : reviewAnalysisMessage(reason).message
            fail(record, reason, source)
            const review = record.review
            if (review !== null && !isNonFailureOperation(reason)) {
              this.publishToastFailure({ kind: 'failure', review, headOid: scope.headOid,
                source, retry: async () => { await this.ensureFileDiff(fileId, true) } })
            }
          }
        } finally {
          state.loading = false
        }
        return state
      }
      const previous = fileDiffQueues.get(toRaw(this))
      const promise = previous === undefined ? fetch() : previous.then(fetch, fetch)
      entry.promise = promise
      requests.set(key, entry)
      fileDiffQueues.set(toRaw(this), promise)
      try {
        return await promise
      } finally {
        if (requests.get(key) === entry) requests.delete(key)
        if (fileDiffQueues.get(toRaw(this)) === promise) fileDiffQueues.delete(toRaw(this))
      }
    },
    async requestVisibleFileDiffs(fileIds: readonly string[]): Promise<void> {
      this.visibleDiffFileIds = [...new Set(fileIds)]
      const previous = prefetchWorkers.get(toRaw(this))
      if (previous !== undefined) return previous
      const run = async (): Promise<void> => {
        while (this.active.analysis !== null) {
          const files = this.active.analysis.files
          const next = this.visibleDiffFileIds.find(id => files.some(file => file.id === id) && needsFileDiff(this.active.fileDiffs[id]))
          if (next === undefined) return
          await this.ensureFileDiff(next)
        }
      }
      const worker = Promise.resolve().then(run).finally(() => {
        prefetchWorkers.delete(toRaw(this))
        const files = this.active.analysis?.files ?? []
        if (this.visibleDiffFileIds.some(id => files.some(file => file.id === id) && needsFileDiff(this.active.fileDiffs[id]))) {
          return this.requestVisibleFileDiffs(this.visibleDiffFileIds)
        }
      })
      prefetchWorkers.set(toRaw(this), worker)
      return worker
    },
    clearSelectedDiff(): void {
      const tasks = useBackgroundTasksStore()
      if (this.selectedDiffTaskId !== null) tasks.abandon(this.selectedDiffTaskId)
      this.selectedDiffTaskId = null
      if (this.selectedDiffOrdinal !== null) this.pinPage(this.selectedDiffOrdinal, false)
      this.selectedDiffOrdinal = null
      this.diffGeneration += 1
      this.selectedDiff = null
      this.selectedAnchor = null
      this.diffError = null
    },
    isCurrent(key: string, generation: number): boolean {
      return this.activeKey === key && this.requestGeneration === generation
    },
    evictRecord(key: string): void {
      const record = this.records[key]
      if (record === undefined) return
      this.invalidatePageRequests(record)
      if (this.activeScopeKey === key) {
        this.clearSelectedDiff()
        this.invalidateFileDiffRequests()
        this.activeScopeKey = null
        this.activeKey = null
        this.activeHeadOid = null
        this.activeReview = null
        this.requestGeneration += 1
        this.transient = emptyRecord()
      } else {
        const pending = diffRequests.get(toRaw(this))
        if (pending !== undefined) {
          for (const [requestKey, request] of pending) {
            if (request.scopeKey === key) {
              request.state.loading = false
              pending.delete(requestKey)
            }
          }
        }
      }
      record.analysis = null
      record.manifest = null
      record.review = null
      record.pages = {}
      record.fileDiffs = {}
      record.pageErrors = {}
      record.pageErrorCodes = {}
      record.pageErrorDetails = {}
      record.pageRecoveries = {}
      record.pageWaiting = {}
      record.pageLoading = {}
      record.pageExpansions = {}
      record.nodePages.clear()
      record.pageFileIds.clear()
      record.filePageOrdinals.clear()
      record.failures = {}
      record.credentialWaitingSources.clear()
      record.pinnedOrdinals = []
      pageGenerationReloads.delete(record)
      delete this.records[key]
    },
    closeReview(review: WorkspaceReview): void {
      for (const [key, record] of Object.entries(this.records)) {
        if (record.review !== null && sameReview(record.review, review)) this.evictRecord(key)
      }
      if (this.activeReview !== null && sameReview(this.activeReview, review)) {
        this.activeKey = null
        this.activeHeadOid = null
        this.activeReview = null
        this.activeScopeKey = null
        this.requestGeneration += 1
        this.transient = emptyRecord()
        this.clearSelectedDiff()
        this.invalidateFileDiffRequests()
      }
      this.publishToastFailure({ kind: 'close', review })
    },
    deactivate(unmounted = false): void {
      this.activeKey = null
      this.activeHeadOid = null
      this.activeReview = null
      this.activeScopeKey = null
      this.requestGeneration += 1
      this.transient = emptyRecord()
      this.clearSelectedDiff()
      this.invalidateFileDiffRequests()
      this.publishToastFailure({ kind: unmounted ? 'unmount' : 'deactivate' })
    },
    updateProgress(key: string, generation: number, progress: ReviewRepositoryProgress): void {
      if (!this.isCurrent(key, generation) || !this.active.loading && !this.active.analyzing) return
      if (progress.phase === 'complete') return
      const accepted = monotonicReviewProgress(this.active.progress, progress)
      if (accepted === null) return
      this.active.phase = accepted.phase
      this.active.progress = accepted
      const review = this.activeReview
      if (review === null) return
      const account = useProvidersStore().accounts.find(candidate => candidate.connectionId === review.connectionId) ?? null
      const task = this.analysisTask(providerReviewTaskKey(review, account))
      if (task === undefined) return
      const tasks = useBackgroundTasksStore()
      tasks.describe(task.taskId, reviewProgressTaskDetail(accepted.phase, accepted, this.active.analyzing, this.active.headRestartCount))
      const fraction = reviewTaskProgress(accepted, accepted.phase)
      tasks.report(task.taskId, Math.round((fraction ?? 0) * BACKGROUND_TASK_PERCENT),
        fraction === null ? null : BACKGROUND_TASK_PERCENT)
    },
    activate(scope: ReviewAnalysisScope): ReviewAnalysisRecord {
      const key = reviewAnalysisScopeKey(scope)
      if (this.activeScopeKey !== key) {
        if (this.activeScopeKey !== null) {
          const previous = this.records[this.activeScopeKey]
          if (previous !== undefined) this.invalidatePageRequests(previous)
        }
        this.clearSelectedDiff()
        this.invalidateFileDiffRequests()
      }
      this.activeScopeKey = key
      const record = this.records[key] ?? emptyRecord()
      delete this.records[key]
      this.records[key] = record
      while (Object.keys(this.records).length > REVIEW_RECORD_LIMIT) {
        const oldest = Object.keys(this.records).find(candidate => candidate !== key
          && !Object.values(this.failureScopes).some(failure => failure.scopeKey === candidate))
        if (oldest === undefined) break
        this.evictRecord(oldest)
      }
      return this.records[key]!
    },
    async requestPage(ordinal: number, retry = false, refreshed = false): Promise<void> {
      const record = this.active
      const manifest = record.manifest
      const review = record.review
      if (manifest === null || review === null || !Number.isSafeInteger(ordinal) || ordinal < 0 || ordinal >= manifest.stackIds.length
        || manifest.pendingStackIds?.includes(manifest.stackIds[ordinal])
        || record.pageLoading[ordinal] || record.pages[ordinal] !== undefined
        || !refreshed && record.pageRecoveries[ordinal] !== undefined && record.pageRecoveries[ordinal] !== 'retry'
        || !retry && record.pageErrors[ordinal] !== undefined) return
      const scopeKey = reviewAnalysisScopeKey(manifest.scope)
      const generation = record.pageGeneration
      delete record.pageWaiting[ordinal]
      record.pageLoading[ordinal] = true
      const tasks = useBackgroundTasksStore()
      const pageOwnerKey = failureMessageKey(review, failureSource(REVIEW_FAILURE_SOURCE.page, String(ordinal)),
        scopeKey, manifest.scope.headOid)
      record.pageTaskOwnerKeys.add(pageOwnerKey)
      const startedTaskId = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'review-analysis-page', subject: `${review.fullPath}#${review.number}`,
        identityKey: pageOwnerKey,
        detail: REVIEW_CONSTELLATION_COPY.pageTaskDetail(ordinal, manifest.stackIds.length, REVIEW_REPOSITORY_PHASE_COPY.resolving) })
      record.pageTaskIds[ordinal] = startedTaskId
      const taskId = record.pageTaskIds[ordinal]
      const current = (): boolean => this.activeScopeKey === scopeKey && this.records[scopeKey] === record
        && record.manifest?.generation === manifest.generation
        && record.pageGeneration === generation && record.pageTaskIds[ordinal] === taskId
      tasks.report(taskId, 0, REVIEW_PAGE_PROGRESS_TOTAL)
      let cancelled = false
      try {
        const pendingExpansionWrite = expansionWrites.get(toRaw(this))
        if (pendingExpansionWrite !== undefined) await pendingExpansionWrite
        const page = await getReviewAnalysisPage(review, ordinal, value => {
          if (current()) tasks.describe(taskId, REVIEW_CONSTELLATION_COPY.pageTaskDetail(ordinal, manifest.stackIds.length, REVIEW_REPOSITORY_PHASE_COPY[value.phase]))
        })
        if (!current()) { cancelled = true; return }
        if (page !== null && page.generation !== manifest.generation) {
          if (pageGenerationReloads.get(record) === manifest.generation) {
            throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
          }
          pageGenerationReloads.set(record, manifest.generation)
          await this.load(review, manifest.scope.headOid, true)
          return
        }
        if (page === null || !validPage(manifest, ordinal, page)) {
          throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
        }
        const pageNodes = await getReviewNodeExpansions(manifest.scope, ordinal)
        if (!current()) { cancelled = true; return }
        const pageFileIds = new Set(page.stack.fileIds)
        if (pageNodes === null || pageNodes.some(node => !pageFileIds.has(node.fileId))
          || !validPageCoverage(record, ordinal, pageFileIds)) {
          throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
        }
        record.pageFileIds.set(ordinal, pageFileIds)
        for (const id of pageFileIds) record.filePageOrdinals.set(id, ordinal)
        record.pages[ordinal] = markRaw(page)
        record.pageExpansions[ordinal] = new Set(pageNodes.map(reviewNodeKey))
        for (const file of page.files) {
          record.nodePages.set(reviewNodeKey({ kind: 'file', fileId: file.id }), { ordinal, fileId: file.id })
          for (const section of file.sectionTree?.sections ?? []) {
            record.nodePages.set(reviewNodeKey({ kind: 'section', fileId: file.id, sectionId: section.id }), { ordinal, fileId: file.id })
          }
        }
        if (retry && Math.abs(ordinal - record.activeOrdinal) > REVIEW_PAGE_WINDOW_RADIUS) {
          record.pinnedOrdinals = [...new Set([...record.pinnedOrdinals, ordinal])].slice(-REVIEW_PAGE_PIN_LIMIT)
        }
        this.evictPages(record)
        record.analysis = assembledAnalysis(record)
        delete record.pageErrors[ordinal]
        delete record.pageErrorCodes[ordinal]
        delete record.pageErrorDetails[ordinal]
        delete record.pageRecoveries[ordinal]
        delete record.pageWaiting[ordinal]
        clearFailure(record, failureSource(REVIEW_FAILURE_SOURCE.page, String(ordinal)))
        this.publishToastFailure({ kind: 'success', review, headOid: manifest.scope.headOid,
          source: failureSource(REVIEW_FAILURE_SOURCE.page, String(ordinal)) })
        tasks.report(taskId, REVIEW_PAGE_PROGRESS_TOTAL, REVIEW_PAGE_PROGRESS_TOTAL)
        tasks.settle(taskId)
      } catch (reason: unknown) {
        if (isJobCancelled(reason) || isJobSuperseded(reason) || isSuperseded(reason)) cancelled = true
        if (current()) {
          if (cancelled) {
            delete record.pageWaiting[ordinal]
            return
          }
          if (headMoveRefusal(reason)) {
            await this.restartForNewHead(review, null)
            return
          }
          if (isPendingOperation(reason)) {
            record.pageWaiting[ordinal] = true
            return
          }
          delete record.pageWaiting[ordinal]
          const reportedMessage = reviewAnalysisMessage(reason).message
          record.pageErrors[ordinal] = reportedMessage
          record.pageErrorCodes[ordinal] = ipcErrorCode(reason) ?? 'ipc'
          record.pageErrorDetails[ordinal] = errorMessage(reason, REVIEW_ANALYSIS_COPY.loadFailed)
          const recovery = pageRecovery(reason)
          record.pageRecoveries[ordinal] = recovery
          fail(record, reason, failureSource(REVIEW_FAILURE_SOURCE.page, String(ordinal)))
          this.publishToastFailure({ kind: 'failure', review, headOid: manifest.scope.headOid,
            source: failureSource(REVIEW_FAILURE_SOURCE.page, String(ordinal)),
            retry: () => this.requestPage(ordinal, true, true) })
          tasks.fail(taskId, record.pageErrors[ordinal], recovery === 'retry' ? {
            available: () => this.activeReview !== null && sameReview(this.activeReview, review)
              && useMessagesStore().items.some(item => item.key === pageOwnerKey),
            run: () => { void (async () => {
              if (this.activeReview === null || !sameReview(this.activeReview, review)) return
              if (this.active.manifest === null) await this.load(review, manifest.scope.headOid, true)
              if (this.active.manifest !== null && this.active.manifest.scope.headOid === manifest.scope.headOid
                && useMessagesStore().items.some(item => item.key === pageOwnerKey)) await this.requestPage(ordinal, true, true)
            })() },
          } : null, false, record.pageErrorCodes[ordinal], false, pageOwnerKey, true)
        }
      } finally {
        if (record.pageTaskIds[ordinal] === taskId) {
          delete record.pageTaskIds[ordinal]
          record.pageLoading[ordinal] = false
        }
        if (cancelled) tasks.settleCancelled(taskId)
        else tasks.abandon(taskId)
        const ownerHasPendingPage = Object.values(record.pageTaskIds).some(id =>
          tasks.tasks.some(task => task.id === id && task.identityKey === pageOwnerKey))
        if (!ownerHasPendingPage) record.pageTaskOwnerKeys.delete(pageOwnerKey)
      }
    },
    evictPages(record: ReviewAnalysisRecord): void {
      const pinned = new Set(record.pinnedOrdinals)
      for (const ordinal of Object.keys(record.pages).map(Number)) {
        if (Math.abs(ordinal - record.activeOrdinal) > REVIEW_PAGE_WINDOW_RADIUS && !pinned.has(ordinal)) {
          const page = record.pages[ordinal]
          if (page !== undefined) for (const file of page.files) {
            delete record.fileDiffs[file.id]
            record.nodePages.delete(reviewNodeKey({ kind: 'file', fileId: file.id }))
            for (const section of file.sectionTree?.sections ?? []) {
              record.nodePages.delete(reviewNodeKey({ kind: 'section', fileId: file.id, sectionId: section.id }))
            }
          }
          delete record.pages[ordinal]
          delete record.pageExpansions[ordinal]
        }
      }
    },
    async focusStack(ordinal: number, refreshed = false): Promise<void> {
      const record = this.active
      if (record.manifest === null || ordinal < 0 || ordinal >= record.manifest.stackIds.length) return
      if (record.activeOrdinal !== ordinal) {
        record.activeOrdinal = ordinal
        this.evictPages(record)
        record.analysis = assembledAnalysis(record)
      }
      await Promise.all(Array.from({ length: REVIEW_PAGE_CONCURRENCY }, (_, offset) =>
        this.requestPage(ordinal + offset - REVIEW_PAGE_WINDOW_RADIUS, refreshed, refreshed)))
    },
    pinPage(ordinal: number, pinned: boolean): void {
      const record = this.active
      record.pinnedOrdinals = pinned
        ? [...new Set([...record.pinnedOrdinals, ordinal])].slice(-REVIEW_PAGE_PIN_LIMIT)
        : record.pinnedOrdinals.filter(value => value !== ordinal)
      this.evictPages(record)
      record.analysis = assembledAnalysis(record)
    },
    async restorePreferences(scope: ReviewAnalysisScope, key: string, generation: number): Promise<void> {
      const record = this.activate(scope)
      const request = Symbol()
      preferenceRequests.set(toRaw(record), request)
      record.preferencesLoading = true
      try {
        const density = await getReviewDensity(scope.providerAccountId)
        if (!this.isCurrent(key, generation) || this.activeScopeKey !== reviewAnalysisScopeKey(scope)) return
        if (density !== null) {
          record.density = density
          record.savedDensity = density
        }
        clearFailure(record, failureSource(REVIEW_FAILURE_SOURCE.preferences))
        if (record.review !== null) {
          this.publishToastFailure({ kind: 'success', review: record.review, headOid: scope.headOid,
            source: failureSource(REVIEW_FAILURE_SOURCE.preferences) })
        }
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation) && this.activeScopeKey === reviewAnalysisScopeKey(scope)) {
          fail(record, reason, failureSource(REVIEW_FAILURE_SOURCE.preferences))
          const review = record.review
          if (review !== null && !isNonFailureOperation(reason)) {
            this.publishToastFailure({ kind: 'failure', review, headOid: scope.headOid,
              source: failureSource(REVIEW_FAILURE_SOURCE.preferences), retry: async () => {
                const currentKey = this.activeKey
                if (currentKey !== null) await this.restorePreferences(scope, currentKey, this.requestGeneration)
              } })
          }
        }
      } finally {
        if (preferenceRequests.get(toRaw(record)) === request) {
          record.preferencesLoading = false
          preferenceRequests.delete(toRaw(record))
        }
      }
    },
    async load(review: WorkspaceReview, headOid: string | null, reload = false): Promise<void> {
      const key = reviewKey(review, headOid)
      if (!reload && this.activeKey === key && (this.active.loading || this.active.analyzing || this.active.preferencesLoading)) return
      const headRestartCount = reload && this.activeReview !== null && sameReview(this.activeReview, review)
        ? this.active.headRestartCount : 0
      const generation = ++this.requestGeneration
      this.activeKey = key
      this.activeHeadOid = headOid
      this.activeReview = review
      this.clearSelectedDiff()
      this.invalidateFileDiffRequests()
      if (this.activeScopeKey !== null) this.invalidatePageRequests(this.active)
      this.activeScopeKey = null
      this.transient = { ...emptyRecord(), loading: true, phase: 'resolving', headRestartCount }
      this.publishToastFailure({ kind: 'switch', review })
      try {
        const manifest = await fetchReadyManifest(
          review,
          headOid,
          (progress) => this.updateProgress(key, generation, progress),
          () => this.isCurrent(key, generation),
          false,
        )
        if (!this.isCurrent(key, generation)) return
        if (manifest === null) {
          this.transient.loading = false
          this.transient.phase = null
          return
        }
        if (headOid !== null && manifest.scope.headOid !== headOid) {
          await this.restartForNewHead(review, manifest.scope.headOid)
          return
        }
        const queuedProgress = headOid === null ? null
          : await getReviewPrecomputeProgress(review, headOid)
        if (!this.isCurrent(key, generation)) return
        const record = this.activate(manifest.scope)
        record.headRestartCount = headRestartCount
        const acceptedProgress = queuedProgress === null ? this.transient.progress
          : monotonicReviewProgress(this.transient.progress, queuedProgress) ?? this.transient.progress
        record.phase = manifest.complete && queuedProgress === null ? null : (acceptedProgress?.phase ?? this.transient.phase)
        record.progress = manifest.complete && queuedProgress === null ? null : acceptedProgress
        record.repositoryRefusal = null
        record.manifest = markRaw(manifest)
        record.review = review
        record.pages = {}
        record.pageWaiting = {}
        record.pageLoading = {}
        record.pageExpansions = {}
        record.nodePages.clear()
        record.pageFileIds.clear()
        record.filePageOrdinals.clear()
        this.invalidatePageRequests(record)
        record.fileDiffs = {}
        record.pinnedOrdinals = []
        record.activeOrdinal = Math.min(record.activeOrdinal, Math.max(0, manifest.stackIds.length - 1))
        record.analysis = assembledAnalysis(record)
        record.loading = true
        record.analyzing = !manifest.complete || queuedProgress !== null
        record.credentialWaitingSources.clear()
        clearFailure(record, failureSource(REVIEW_FAILURE_SOURCE.analysis))
        syncFailure(record)
        try {
          await Promise.all([this.focusStack(record.activeOrdinal, true), this.restorePreferences(manifest.scope, key, generation)])
        } finally {
          if (this.isCurrent(key, generation)) record.loading = false
        }
        if (record.analyzing) void this.followPublication(review, headOid, key, generation, record)
        if (this.isCurrent(key, generation)) this.publishToastFailure({ kind: 'success', review,
          headOid: manifest.scope.headOid })
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation)) {
          if (headMoveRefusal(reason)) {
            await this.restartForNewHead(review, null)
            return
          }
          this.transient.loading = false
          this.transient.phase = null
          failTarget(this.transient, reason)
          if (!isNonFailureOperation(reason)) this.publishToastFailure({
            kind: 'failure', review, headOid, source: REVIEW_ANALYSIS_SOURCE,
            retry: () => this.retryTrackedAnalysis(review, headOid),
          })
        }
      }
    },
    async followPublication(
      review: WorkspaceReview,
      headOid: string | null,
      key: string,
      generation: number,
      record: ReviewAnalysisRecord,
      reanalyzed = false,
    ): Promise<void> {
      try {
        while (this.isCurrent(key, generation) && record.analyzing) {
          await new Promise<void>(resolve => setTimeout(resolve, REVIEW_PRECOMPUTE_POLL_MS))
          if (!this.isCurrent(key, generation)) return
          let queuedProgress: ReviewRepositoryProgress | null = null
          if (headOid !== null) {
            queuedProgress = await getReviewPrecomputeProgress(review, headOid)
            if (queuedProgress !== null) this.updateProgress(key, generation, queuedProgress)
          }
          const manifest = await fetchManifest(review, progress => this.updateProgress(key, generation, progress))
          if (!this.isCurrent(key, generation)) return
          if (manifest === null) continue
          if (record.manifest !== null && manifest.scope.headOid !== record.manifest.scope.headOid) {
            await this.restartForNewHead(review, manifest.scope.headOid)
            return
          }
          if (record.manifest?.generation !== manifest.generation) {
            await this.load(review, headOid, true)
            return
          }
          if ((record.manifest.pendingStackIds?.length ?? 0) !== (manifest.pendingStackIds?.length ?? 0) || record.manifest.complete !== manifest.complete) {
            record.manifest = markRaw(manifest)
            await this.focusStack(record.activeOrdinal)
          }
          if (manifest.complete && queuedProgress === null) {
            if (reanalyzed) allowReanalyzedPageRetries(record)
            record.analyzing = false
            record.phase = null
            record.progress = null
          }
        }
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation)) {
          if (headMoveRefusal(reason)) {
            await this.restartForNewHead(review, null)
            return
          }
          fail(record, reason, failureSource(REVIEW_FAILURE_SOURCE.analysis))
          record.analyzing = false
          record.phase = null
          if (!isNonFailureOperation(reason)) this.publishToastFailure({
            kind: 'failure', review, headOid, source: REVIEW_ANALYSIS_SOURCE,
            retry: () => this.retryTrackedAnalysis(review, headOid),
          })
        }
      }
    },
    async analyze(review: WorkspaceReview, headOid: string | null, initialHeadRestartCount = 0): Promise<void> {
      let key = reviewKey(review, headOid)
      if (this.activeKey === key && (this.active.analyzing || this.active.preferencesLoading)) return
      const generation = ++this.requestGeneration
      this.activeKey = key
      this.activeHeadOid = headOid
      this.activeReview = review
      this.clearSelectedDiff()
      this.invalidateFileDiffRequests()
      const retained = this.activeScopeKey !== null && this.active.review !== null
        && sameReview(this.active.review, review) && reviewScopeHeadOid(this.activeScopeKey) === headOid
        ? this.active : null
      if (retained !== null) {
        this.invalidatePageRequests(retained)
        retained.analyzing = true
        retained.phase = 'resolving'
        retained.headRestartCount = initialHeadRestartCount
      } else {
        this.activeScopeKey = null
        this.transient = { ...emptyRecord(), analyzing: true, phase: 'resolving', headRestartCount: initialHeadRestartCount }
      }
      let expectedHeadOid = headOid
      let restartCount = initialHeadRestartCount
      const restart = (nextHeadOid: string | null): void => {
        restartCount += 1
        expectedHeadOid = nextHeadOid
        key = reviewKey(review, nextHeadOid)
        this.activeKey = key
        this.activeHeadOid = nextHeadOid
        this.activeScopeKey = null
        this.transient = { ...emptyRecord(), analyzing: true, phase: 'resolving', headRestartCount: restartCount }
        this.recordHeadRestart(review, nextHeadOid, restartCount)
      }
      if (restartCount > REVIEW_HEAD_RESTART_LIMIT) {
        failTarget(this.active, new ReviewAnalysisLocalError('headRestartLimit'), 'analysis')
        this.active.analyzing = false
        this.active.phase = null
        this.publishToastFailure({ kind: 'failure', review, headOid: expectedHeadOid,
          source: REVIEW_ANALYSIS_SOURCE, retry: () => this.retryTrackedAnalysis(review, expectedHeadOid) })
        return
      }
      while (restartCount <= REVIEW_HEAD_RESTART_LIMIT) {
        try {
          const attemptKey = key
          const attemptRestartCount = restartCount
          const onProgress = (progress: ReviewRepositoryProgress): void => {
            if (attemptRestartCount === restartCount) this.updateProgress(attemptKey, generation, progress)
          }
          const started = await analyzePullRequest(review, onProgress)
          const manifest = started ?? await fetchReadyManifest(
            review, expectedHeadOid, onProgress, () => this.isCurrent(key, generation), true,
          )
          if (!this.isCurrent(key, generation)) return
          if (!validManifest(manifest)) throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
          if (expectedHeadOid !== null && manifest.scope.headOid !== expectedHeadOid) {
            if (restartCount >= REVIEW_HEAD_RESTART_LIMIT) throw new ReviewAnalysisLocalError('headRestartLimit')
            restart(manifest.scope.headOid)
            continue
          }
          if (expectedHeadOid === null) {
            expectedHeadOid = manifest.scope.headOid
            key = reviewKey(review, expectedHeadOid)
            this.activeKey = key
            this.activeHeadOid = expectedHeadOid
            this.updateAnalysisTaskHead(review, expectedHeadOid, restartCount > 0)
          }
          const queuedProgress = started === null
            ? await getReviewPrecomputeProgress(review, manifest.scope.headOid) : null
          if (!this.isCurrent(key, generation)) return
          const publicationPending = !manifest.complete || queuedProgress !== null
          if (!publicationPending) {
            const previousRecord = this.records[reviewAnalysisScopeKey(manifest.scope)]
            if (previousRecord !== undefined) allowReanalyzedPageRetries(previousRecord)
          }
          this.requestGeneration += 1
          const completedGeneration = this.requestGeneration
          const record = this.activate(manifest.scope)
          record.headRestartCount = restartCount
          record.phase = null
          record.progress = null
          record.repositoryRefusal = null
          record.manifest = markRaw(manifest)
          record.review = review
          record.pages = {}
          record.pageWaiting = {}
          record.pageLoading = {}
          record.pageExpansions = {}
          record.nodePages.clear()
          record.pageFileIds.clear()
          record.filePageOrdinals.clear()
          this.invalidatePageRequests(record)
          record.fileDiffs = {}
          record.pinnedOrdinals = []
          record.activeOrdinal = 0
          record.analysis = assembledAnalysis(record)
          record.analyzing = true
          record.credentialWaitingSources.clear()
          clearFailure(record, failureSource(REVIEW_FAILURE_SOURCE.analysis))
          syncFailure(record)
          try {
            await Promise.all([this.focusStack(0, true), this.restorePreferences(manifest.scope, key, completedGeneration)])
          } finally {
            record.analyzing = publicationPending
          }
          if (publicationPending) void this.followPublication(review, manifest.scope.headOid, key, completedGeneration, record, true)
          if (this.isCurrent(key, completedGeneration)) this.publishToastFailure({ kind: 'success', review,
            headOid: manifest.scope.headOid })
          return
        } catch (reason: unknown) {
          if (this.isCurrent(key, generation)) {
            let failure = reason
            if (headMoveRefusal(reason)) {
              if (restartCount < REVIEW_HEAD_RESTART_LIMIT) {
                restart(null)
                continue
              }
              failure = new ReviewAnalysisLocalError('headRestartLimit')
            }
            this.requestGeneration += 1
            failTarget(this.active, failure, 'analysis')
            this.active.loading = false
            this.active.analyzing = false
            this.active.phase = null
            if (!isNonFailureOperation(reason)) this.publishToastFailure({
              kind: 'failure', review, headOid: expectedHeadOid, source: REVIEW_ANALYSIS_SOURCE,
              retry: () => this.retryTrackedAnalysis(review, expectedHeadOid),
            })
          }
          return
        }
      }
    },
    async updateDensity(request: SetReviewDensityRequest): Promise<void> {
      const scopeKey = this.activeScopeKey
      const record = this.active
      if (scopeKey === null || record.preferencesLoading || record.analysis === null
        || record.analysis.scope.providerAccountId !== request.providerAccountId) return
      const headOid = record.analysis.scope.headOid
      const generation = ++this.densityGeneration
      record.density = request.density
      const write = async (): Promise<void> => {
        try {
          const density = await setReviewDensity(request)
          record.savedDensity = density
          if (this.activeScopeKey === scopeKey && this.densityGeneration === generation) record.density = density
          if (this.activeScopeKey === scopeKey && record.review !== null) {
            clearFailure(record, failureSource(REVIEW_FAILURE_SOURCE.density))
            this.publishToastFailure({ kind: 'success', review: record.review, headOid,
              source: failureSource(REVIEW_FAILURE_SOURCE.density) })
          }
        } catch (reason: unknown) {
          if (this.activeScopeKey === scopeKey && this.densityGeneration === generation) {
            record.density = record.savedDensity
            fail(record, reason, failureSource(REVIEW_FAILURE_SOURCE.density))
            const review = record.review
            if (review !== null && !isNonFailureOperation(reason)) {
              this.publishToastFailure({ kind: 'failure', review, headOid,
                source: failureSource(REVIEW_FAILURE_SOURCE.density), retry: () => this.updateDensity(request) })
            }
          }
        }
      }
      const previousWrite = densityWrites.get(toRaw(this))
      const saving = previousWrite === undefined ? write() : previousWrite.then(write)
      densityWrites.set(toRaw(this), saving)
      await saving
    },
    async updateNodeExpanded(request: SetReviewNodeExpandedRequest): Promise<void> {
      const scopeKey = this.activeScopeKey
      const record = this.active
      if (scopeKey === null || record.analysis === null || reviewAnalysisScopeKey(request.scope) !== scopeKey) return
      const source = failureSource(REVIEW_FAILURE_SOURCE.expansion, reviewNodeKey(request.nodeId))
      const write = async (): Promise<void> => {
        try {
          const delta = await setReviewNodeExpanded(request)
          if (!sameReviewNode(delta.nodeId, request.nodeId) || delta.expanded !== request.expanded) {
            throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
          }
          if (this.activeScopeKey === scopeKey && this.records[scopeKey] === record) {
            const location = record.nodePages.get(reviewNodeKey(delta.nodeId))
            if (location !== undefined) {
              const nodes = record.pageExpansions[location.ordinal]
              if (nodes === undefined) throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
              const key = reviewNodeKey(delta.nodeId)
              const currentlyExpanded = nodes.has(key)
              if (delta.expanded && !currentlyExpanded) {
                nodes.add(key)
              } else if (!delta.expanded && currentlyExpanded) {
                nodes.delete(key)
              }
            }
            clearFailure(record, source)
            if (record.review !== null) {
              this.publishToastFailure({ kind: 'success', review: record.review, headOid: request.scope.headOid,
                source })
            }
          }
        } catch (reason: unknown) {
          if (this.activeScopeKey === scopeKey && this.records[scopeKey] === record) {
            if (isNonFailureOperation(reason)) {
              fail(record, reason, source)
              return
            }
            fail(record, reason, source)
            if (record.review !== null) this.publishToastFailure({ kind: 'failure', review: record.review,
              headOid: request.scope.headOid, source, retry: () => this.updateNodeExpanded(request) })
          }
        }
      }
      const previous = expansionWrites.get(toRaw(this))
      const saving = previous === undefined ? write() : previous.then(write)
      expansionWrites.set(toRaw(this), saving)
      await saving
    },
    async updateNodesExpanded(request: SetReviewNodesExpandedRequest): Promise<void> {
      const scopeKey = this.activeScopeKey
      const record = this.active
      if (scopeKey === null || record.analysis === null || reviewAnalysisScopeKey(request.scope) !== scopeKey) return
      const sources = [...new Set(request.nodeIds.map(nodeId => failureSource(REVIEW_FAILURE_SOURCE.expansion, reviewNodeKey(nodeId))))]
      const write = async (): Promise<void> => {
        try {
          const deltas = await setReviewNodesExpanded(request)
          const requested = new Set(request.nodeIds.map(reviewNodeKey))
          if (deltas.some(delta => !requested.has(reviewNodeKey(delta.nodeId)) || delta.expanded !== request.expanded)) {
            throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
          }
          if (this.activeScopeKey === scopeKey && this.records[scopeKey] === record) {
            if (deltas.some(delta => {
              const location = record.nodePages.get(reviewNodeKey(delta.nodeId))
              return location !== undefined && record.pageExpansions[location.ordinal] === undefined
            })) throw new ReviewAnalysisApiError({ code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload })
            for (const delta of deltas) {
              const key = reviewNodeKey(delta.nodeId)
              const location = record.nodePages.get(key)
              const nodes = location === undefined ? undefined : record.pageExpansions[location.ordinal]
              if (nodes !== undefined) {
                if (delta.expanded) nodes.add(key)
                else nodes.delete(key)
              }
              const source = failureSource(REVIEW_FAILURE_SOURCE.expansion, key)
              clearFailure(record, source)
              if (record.review !== null) this.publishToastFailure({ kind: 'success', review: record.review,
                headOid: request.scope.headOid, source })
            }
          }
        } catch (reason: unknown) {
          if (this.activeScopeKey === scopeKey && this.records[scopeKey] === record) {
            if (isNonFailureOperation(reason)) {
              for (const source of sources) fail(record, reason, source)
              return
            }
            for (const source of sources) {
              fail(record, reason, source)
              if (record.review !== null) this.publishToastFailure({ kind: 'failure', review: record.review,
                headOid: request.scope.headOid, source, retry: async () => {
                  const nodeId = request.nodeIds.find(candidate =>
                    source === failureSource(REVIEW_FAILURE_SOURCE.expansion, reviewNodeKey(candidate)))
                  if (nodeId === undefined) throw new RangeError(source)
                  await this.updateNodeExpanded({ scope: request.scope, nodeId, expanded: request.expanded })
                } })
            }
          }
        }
      }
      const previous = expansionWrites.get(toRaw(this))
      const saving = previous === undefined ? write() : previous.then(write)
      expansionWrites.set(toRaw(this), saving)
      await saving
    },
    async selectAnchor(anchor: ReviewAnchor, fileId: string): Promise<void> {
      const record = this.active
      const tasks = useBackgroundTasksStore()
      if (this.selectedDiffTaskId !== null) tasks.abandon(this.selectedDiffTaskId)
      this.selectedDiffTaskId = null
      const analysis = record.analysis
      if (analysis === null) return
      const scope = analysis.scope
      const scopeKey = reviewAnalysisScopeKey(scope)
      const ordinal = record.nodePages.get(reviewNodeKey({ kind: 'file', fileId }))?.ordinal
      if (this.selectedDiffOrdinal !== null && this.selectedDiffOrdinal !== ordinal) this.pinPage(this.selectedDiffOrdinal, false)
      this.selectedDiffOrdinal = ordinal ?? null
      if (ordinal !== undefined) this.pinPage(ordinal, true)
      const generation = ++this.diffGeneration
      this.selectedAnchor = anchor
      this.selectedDiff = null
      this.diffError = null
      const file = analysis.files.find(candidate => candidate.id === fileId)
      const taskId = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'review-file-diff',
        subject: file?.path ?? fileId, identityKey: JSON.stringify([scopeKey, fileId]) })
      tasks.reveal(taskId)
      this.selectedDiffTaskId = taskId
      const current = (): boolean => generation === this.diffGeneration && this.activeScopeKey === scopeKey
        && this.selectedDiffTaskId === taskId
      const failTask = (message: string, code?: string): void => {
        tasks.fail(taskId, message, {
          available: () => this.activeScopeKey === scopeKey && this.diffGeneration === generation,
          run: () => { void this.selectAnchor(anchor, fileId) },
        }, record.review === null, code, false, record.review === null
          ? undefined : failureMessageKey(record.review, failureSource(REVIEW_FAILURE_SOURCE.fileDiff, fileId),
            scopeKey, scope.headOid))
      }
      if (anchor.baseOid !== scope.baseOid || anchor.headOid !== scope.headOid) {
        const reason = new ReviewAnalysisLocalError('anchorScopeMismatch')
        this.diffError = reason.message
        fail(record, reason, failureSource(REVIEW_FAILURE_SOURCE.fileDiff, fileId))
        if (record.review !== null) this.publishToastFailure({ kind: 'failure', review: record.review,
          headOid: scope.headOid, source: failureSource(REVIEW_FAILURE_SOURCE.fileDiff, fileId),
          retry: () => this.selectAnchor(anchor, fileId) })
        failTask(reason.message)
        this.selectedDiffTaskId = null
        return
      }
      const state = await this.ensureFileDiff(fileId, true, job => {
        if (current()) tasks.submitted(taskId, job, () => { void this.selectAnchor(anchor, fileId) })
      })
      if (!current()) return
      this.selectedDiff = state.diff
      if (state.diff !== null && state.diff.context === null && state.diff.contextUnavailableReason !== null) {
        tasks.warn({ kind: 'component-progress', subject: REVIEW_ANALYSIS_COPY.title,
          identityKey: JSON.stringify([scopeKey, fileId]) },
          REVIEW_DETAIL_PANE_COPY.contextUnavailable(state.diff.contextUnavailableReason))
      }
      this.diffError = state.error
      this.selectedDiffTaskId = null
      if (state.error !== null) {
        const failureCode = record.failures[failureSource(REVIEW_FAILURE_SOURCE.fileDiff, fileId)]?.code
        failTask(state.error, failureCode)
      } else if (state.diff === null) tasks.abandon(taskId)
      else tasks.settle(taskId)
    },
  },
})
