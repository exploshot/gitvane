import { defineStore } from 'pinia'
import { markRaw, toRaw } from 'vue'
import { REVIEW_REPOSITORY_NOT_FOUND, REVIEW_REPOSITORY_UNAVAILABLE } from '@/constants/reviewRepository'

import { errorMessage } from '@/utils/ipcError'
import {
  analyzePullRequest,
  getReviewAnalysis,
  getReviewDensity,
  getReviewFileDiff,
  getReviewNodeExpansions,
  setReviewDensity,
  setReviewNodeExpanded,
} from '@/api/reviewAnalysis'
import { ReviewAnalysisApiError } from '@/api/reviewAnalysis'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_REPOSITORY_REFUSAL_COPY,
  REVIEW_REPOSITORY_RECOVERY_COPY,
  REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY,
  REVIEW_CAPTURE_COPY,
  REVIEW_CAPTURE_REFUSAL_FIELDS,
  REVIEW_CAPTURE_REFUSAL_KIND,
  REVIEW_CAPTURE_SYNC_REFUSALS,
} from '@/constants/reviewAnalysis'
import type { ReviewCaptureRefusal } from '@/constants/reviewAnalysis'
import type {
  IpcReviewRepositoryRefusal,
  ReviewRepositoryPhase,
  ReviewRepositoryProgress,
  ReviewAnalysis,
  DiffFile,
  ReviewAnchor,
  ReviewAnalysisScope,
  ReviewDensity,
  ReviewNodeId,
  SetReviewDensityRequest,
  SetReviewNodeExpandedRequest,
  WorkspaceReview,
} from '@/types/generated/bindings'

export const REVIEW_DEFAULT_DENSITY: ReviewDensity = '1x'
const REVIEW_DIFF_QUERY_PREFIX = 'review-card-diff:'

export type ReviewAnalysisRecovery = 'syncAndRetry' | 'linkLocalRepository'

export interface ReviewAnalysisFailure {
  message: string
  recovery: ReviewAnalysisRecovery | null
}

export interface ReviewFileDiffState {
  diff: DiffFile | null
  loading: boolean
  error: string | null
}

export interface ReviewAnalysisRecord {
  fileDiffs: Record<string, ReviewFileDiffState>
  analysis: ReviewAnalysis | null
  density: ReviewDensity
  savedDensity: ReviewDensity
  preferencesLoading: boolean
  expandedNodes: ReviewNodeId[]
  loading: boolean
  analyzing: boolean
  phase: ReviewRepositoryPhase | null
  repositoryRefusal: IpcReviewRepositoryRefusal | null
  error: string | null
  recovery: ReviewAnalysisRecovery | null
}

interface ReviewAnalysisState {
  visibleDiffFileIds: string[]
  fileDiffGeneration: number
  fileDiffSequence: number
  records: Record<string, ReviewAnalysisRecord>
  activeKey: string | null
  activeScopeKey: string | null
  transient: ReviewAnalysisRecord
  requestGeneration: number
  densityGeneration: number
  selectedDiff: DiffFile | null
  selectedAnchor: ReviewAnchor | null
  diffLoading: boolean
  diffQueryKey: string
  diffError: string | null
  diffGeneration: number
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

function repositoryRefusal(reason: unknown): IpcReviewRepositoryRefusal | null {
  return reason instanceof ReviewAnalysisApiError && reason.ipcError.refusal?.kind === 'reviewRepository'
    ? reason.ipcError.refusal.reason
    : null
}

export function reviewAnalysisMessage(reason: unknown): ReviewAnalysisFailure {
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
    return {
      message: REVIEW_CAPTURE_COPY[refusal],
      recovery: REVIEW_CAPTURE_SYNC_REFUSALS.includes(refusal) ? 'syncAndRetry' : null,
    }
  }
  return { message: errorMessage(reason, REVIEW_ANALYSIS_COPY.loadFailed), recovery: null }
}

function fail(record: ReviewAnalysisRecord, reason: unknown): void {
  const failure = reviewAnalysisMessage(reason)
  record.error = failure.message
  record.recovery = failure.recovery
  record.repositoryRefusal = repositoryRefusal(reason)
}

function failTarget(record: ReviewAnalysisRecord, reason: unknown): void {
  record.phase = null
  record.analysis = null
  if (reason instanceof ReviewAnalysisApiError && reason.ipcError.code === REVIEW_REPOSITORY_NOT_FOUND) {
    record.error = REVIEW_REPOSITORY_UNAVAILABLE
    record.recovery = 'linkLocalRepository'
    return
  }
  fail(record, reason)
}

function reviewKey(review: WorkspaceReview, headOid: string | null): string {
  return JSON.stringify([review.connectionId, review.remoteId, review.number, headOid])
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

function emptyRecord(): ReviewAnalysisRecord {
  return {
    fileDiffs: {},
    analysis: null,
    density: REVIEW_DEFAULT_DENSITY,
    savedDensity: REVIEW_DEFAULT_DENSITY,
    preferencesLoading: false,
    expandedNodes: [],
    loading: false,
    analyzing: false,
    phase: null,
    repositoryRefusal: null,
    error: null,
    recovery: null,
  }
}

function needsFileDiff(state: ReviewFileDiffState | undefined): boolean {
  return state === undefined || !state.loading && state.diff === null && state.error === null
}

const densityWrites = new WeakMap<object, Promise<void>>()
const expansionWrites = new WeakMap<object, Promise<void>>()
interface ReviewDiffRequest {
  state: ReviewFileDiffState
  promise: Promise<ReviewFileDiffState>
}

const fileDiffQueues = new WeakMap<object, Promise<ReviewFileDiffState>>()
const prefetchWorkers = new WeakMap<object, Promise<void>>()
const diffRequests = new WeakMap<object, Map<string, ReviewDiffRequest>>()

export const useReviewAnalysisStore = defineStore('reviewAnalysis', {
  state: (): ReviewAnalysisState => ({
    visibleDiffFileIds: [],
    fileDiffGeneration: 0,
    fileDiffSequence: 0,
    records: {},
    activeKey: null,
    activeScopeKey: null,
    transient: emptyRecord(),
    requestGeneration: 0,
    densityGeneration: 0,
    selectedDiff: null,
    selectedAnchor: null,
    diffLoading: false,
    diffQueryKey: `${REVIEW_DIFF_QUERY_PREFIX}${crypto.randomUUID()}`,
    diffError: null,
    diffGeneration: 0,
  }),
  getters: {
    active(state): ReviewAnalysisRecord {
      return state.activeScopeKey === null ? state.transient : state.records[state.activeScopeKey] ?? state.transient
    },
  },
  actions: {
    invalidateFileDiffRequests(): void {
      this.fileDiffGeneration += 1
      const pending = diffRequests.get(toRaw(this))
      if (pending !== undefined) {
        for (const request of pending.values()) request.state.loading = false
        pending.clear()
      }
      this.visibleDiffFileIds = []
    },
    async ensureFileDiff(fileId: string, retry = false): Promise<ReviewFileDiffState> {
      const record = this.active
      const analysis = record.analysis
      if (analysis === null) return { diff: null, loading: false, error: REVIEW_ANALYSIS_COPY.anchorDiffMissing }
      const scope = analysis.scope
      const scopeKey = reviewAnalysisScopeKey(scope)
      const key = JSON.stringify([scopeKey, fileId])
      let requests = diffRequests.get(toRaw(this))
      if (requests === undefined) {
        requests = new Map()
        diffRequests.set(toRaw(this), requests)
      }
      const pending = requests.get(key)
      if (pending !== undefined) return pending.promise
      const cached = record.fileDiffs[fileId]
      if (cached !== undefined && (cached.diff !== null || !retry && cached.error !== null)) return cached
      record.fileDiffs[fileId] = { diff: null, loading: true, error: null }
      const state = record.fileDiffs[fileId]
      const generation = this.fileDiffGeneration
      const current = (): boolean => generation === this.fileDiffGeneration && this.activeScopeKey === scopeKey
      const fetch = async (): Promise<ReviewFileDiffState> => {
        try {
          if (!current()) return state
          const sequence = ++this.fileDiffSequence
          const diff = await getReviewFileDiff(scope, fileId, { queryKey: this.diffQueryKey, sequence })
          if (!current()) return state
          if (diff === null) state.error = REVIEW_ANALYSIS_COPY.anchorDiffMissing
          else if (diff.context !== null && (diff.context.target.kind !== 'treeToTree'
            || diff.context.target.oldSha !== scope.baseOid || diff.context.target.newSha !== scope.headOid)) {
            state.error = REVIEW_ANALYSIS_COPY.anchorTargetMismatch
          } else state.diff = diff
        } catch (reason: unknown) {
          if (current()) state.error = reviewAnalysisMessage(reason).message
        } finally {
          state.loading = false
        }
        return state
      }
      const previous = fileDiffQueues.get(toRaw(this))
      const promise = previous === undefined ? fetch() : previous.then(fetch, fetch)
      const entry = { state, promise }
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
      this.diffGeneration += 1
      this.selectedDiff = null
      this.selectedAnchor = null
      this.diffLoading = false
      this.diffError = null
    },
    isCurrent(key: string, generation: number): boolean {
      return this.activeKey === key && this.requestGeneration === generation
    },
    updateProgress(key: string, generation: number, progress: ReviewRepositoryProgress): void {
      if (!this.isCurrent(key, generation) || !this.active.loading && !this.active.analyzing) return
      if (progress.phase === 'complete') return
      this.active.phase = progress.phase
    },
    activate(scope: ReviewAnalysisScope): ReviewAnalysisRecord {
      const key = reviewAnalysisScopeKey(scope)
      if (this.activeScopeKey !== key) {
        this.clearSelectedDiff()
        this.invalidateFileDiffRequests()
      }
      this.activeScopeKey = key
      return this.records[key] ??= emptyRecord()
    },
    async restorePreferences(scope: ReviewAnalysisScope, key: string, generation: number): Promise<void> {
      const record = this.activate(scope)
      record.preferencesLoading = true
      try {
        const [density, expandedNodes] = await Promise.all([
          getReviewDensity(scope.providerAccountId),
          getReviewNodeExpansions(scope),
        ])
        if (!this.isCurrent(key, generation) || this.activeScopeKey !== reviewAnalysisScopeKey(scope)) return
        if (density !== null) {
          record.density = density
          record.savedDensity = density
        }
        record.expandedNodes = expandedNodes ?? []
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation) && this.activeScopeKey === reviewAnalysisScopeKey(scope)) fail(record, reason)
      } finally {
        if (this.isCurrent(key, generation) && this.activeScopeKey === reviewAnalysisScopeKey(scope)) record.preferencesLoading = false
      }
    },
    async load(review: WorkspaceReview, headOid: string | null): Promise<void> {
      const key = reviewKey(review, headOid)
      if (this.activeKey === key && (this.active.loading || this.active.analyzing || this.active.preferencesLoading)) return
      const generation = ++this.requestGeneration
      this.activeKey = key
      this.activeScopeKey = null
      this.clearSelectedDiff()
      this.invalidateFileDiffRequests()
      this.transient = { ...emptyRecord(), loading: true, phase: 'resolving' }
      try {
        const analysis = await getReviewAnalysis(review, (progress) => this.updateProgress(key, generation, progress))
        if (!this.isCurrent(key, generation)) return
        if (analysis === null) {
          this.transient.loading = false
          this.transient.phase = null
          return
        }
        if (headOid !== null && analysis.scope.headOid !== headOid) {
          this.transient.loading = false
          this.transient.phase = null
          this.transient.error = REVIEW_ANALYSIS_COPY.stale
          this.transient.recovery = 'syncAndRetry'
          return
        }
        const record = this.activate(analysis.scope)
        record.phase = null
        record.repositoryRefusal = null
        record.analysis = markRaw(analysis)
        record.loading = false
        record.error = null
        record.recovery = null
        await this.restorePreferences(analysis.scope, key, generation)
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation)) {
          this.transient.loading = false
          this.transient.phase = null
          failTarget(this.transient, reason)
        }
      }
    },
    async analyze(review: WorkspaceReview, headOid: string): Promise<void> {
      const key = reviewKey(review, headOid)
      if (this.activeKey === key && (this.active.loading || this.active.analyzing || this.active.preferencesLoading)) return
      const generation = ++this.requestGeneration
      this.activeKey = key
      this.activeScopeKey = null
      this.clearSelectedDiff()
      this.invalidateFileDiffRequests()
      this.transient = { ...emptyRecord(), analyzing: true, phase: 'resolving' }
      const pending = this.transient
      try {
        const analysis = await analyzePullRequest(review, (progress) => this.updateProgress(key, generation, progress))
        if (!this.isCurrent(key, generation)) return
        if (analysis.scope.headOid !== headOid) {
          pending.analyzing = false
          pending.phase = null
          pending.error = REVIEW_ANALYSIS_COPY.stale
          pending.recovery = 'syncAndRetry'
          return
        }
        const record = this.activate(analysis.scope)
        record.phase = null
        record.repositoryRefusal = null
        record.analysis = markRaw(analysis)
        record.error = null
        record.recovery = null
        record.analyzing = false
        await this.restorePreferences(analysis.scope, key, generation)
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation)) {
          failTarget(pending, reason)
          pending.analyzing = false
          pending.phase = null
        }
      }
    },
    async updateDensity(request: SetReviewDensityRequest): Promise<void> {
      const scopeKey = this.activeScopeKey
      const record = this.active
      if (scopeKey === null || record.preferencesLoading || record.analysis === null
        || record.analysis.scope.providerAccountId !== request.providerAccountId) return
      const generation = ++this.densityGeneration
      record.density = request.density
      const write = async (): Promise<void> => {
        try {
          const density = await setReviewDensity(request)
          record.savedDensity = density
          if (this.activeScopeKey === scopeKey && this.densityGeneration === generation) record.density = density
        } catch (reason: unknown) {
          if (this.activeScopeKey === scopeKey && this.densityGeneration === generation) {
            record.density = record.savedDensity
            fail(record, reason)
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
      const write = async (): Promise<void> => {
        try {
          const expandedNodes = await setReviewNodeExpanded(request)
          if (this.activeScopeKey === scopeKey) record.expandedNodes = expandedNodes
        } catch (reason: unknown) {
          if (this.activeScopeKey === scopeKey) fail(record, reason)
        }
      }
      const previous = expansionWrites.get(toRaw(this))
      const saving = previous === undefined ? write() : previous.then(write)
      expansionWrites.set(toRaw(this), saving)
      await saving
    },
    async selectAnchor(anchor: ReviewAnchor, fileId: string): Promise<void> {
      const record = this.active
      const analysis = record.analysis
      if (analysis === null) return
      const scope = analysis.scope
      const scopeKey = reviewAnalysisScopeKey(scope)
      const generation = ++this.diffGeneration
      this.selectedAnchor = anchor
      this.selectedDiff = null
      this.diffLoading = true
      this.diffError = null
      if (anchor.baseOid !== scope.baseOid || anchor.headOid !== scope.headOid) {
        this.diffLoading = false
        this.diffError = REVIEW_ANALYSIS_COPY.anchorScopeMismatch
        return
      }
      const state = await this.ensureFileDiff(fileId, true)
      if (generation !== this.diffGeneration || this.activeScopeKey !== scopeKey) return
      this.selectedDiff = state.diff
      this.diffError = state.error
      this.diffLoading = false
    },
  },
})
