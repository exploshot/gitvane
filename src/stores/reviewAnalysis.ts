import { defineStore } from 'pinia'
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

export type ReviewAnalysisRecovery = 'syncAndRetry' | 'linkLocalRepository'

export interface ReviewAnalysisFailure {
  message: string
  recovery: ReviewAnalysisRecovery | null
}

export interface ReviewAnalysisRecord {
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

export interface ReviewFileDiffRecord {
  diff: DiffFile | null
  loading: boolean
  error: string | null
}

interface ReviewAnalysisState {
  fileDiffs: Record<string, ReviewFileDiffRecord>
  visibleDiffFileIds: string[]
  fileDiffGeneration: number
  records: Record<string, ReviewAnalysisRecord>
  activeKey: string | null
  activeScopeKey: string | null
  transient: ReviewAnalysisRecord
  requestGeneration: number
  densityGeneration: number
  selectedDiff: DiffFile | null
  selectedAnchor: ReviewAnchor | null
  diffLoading: boolean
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

const densityWrites = new WeakMap<object, Promise<void>>()
const expansionWrites = new WeakMap<object, Promise<void>>()
const fileDiffQueues = new WeakMap<object, Promise<DiffFile | null>>()
const prefetchWorkers = new WeakMap<object, Promise<void>>()
const pendingFileDiffs = new WeakMap<object, Map<string, Promise<DiffFile | null>>>()

function loadFileDiff(
  owner: object,
  scope: ReviewAnalysisScope,
  fileId: string,
  generation: number,
  current: () => boolean,
): Promise<DiffFile | null> {
  let pending = pendingFileDiffs.get(owner)
  if (pending === undefined) {
    pending = new Map()
    pendingFileDiffs.set(owner, pending)
  }
  const key = JSON.stringify([reviewAnalysisScopeKey(scope), generation, fileId])
  const existing = pending.get(key)
  if (existing !== undefined) return existing
  const requests = pending
  const previous = fileDiffQueues.get(owner)
  const fetch = (): Promise<DiffFile | null> => current()
    ? getReviewFileDiff(scope, fileId)
    : Promise.reject(new Error(REVIEW_ANALYSIS_COPY.stale))
  const request = (previous === undefined ? fetch() : previous.then(fetch, fetch))
    .finally(() => { requests.delete(key) })
  fileDiffQueues.set(owner, request)
  requests.set(key, request)
  return request
}

export const useReviewAnalysisStore = defineStore('reviewAnalysis', {
  state: (): ReviewAnalysisState => ({
    fileDiffs: {},
    visibleDiffFileIds: [],
    fileDiffGeneration: 0,
    records: {},
    activeKey: null,
    activeScopeKey: null,
    transient: emptyRecord(),
    requestGeneration: 0,
    densityGeneration: 0,
    selectedDiff: null,
    selectedAnchor: null,
    diffLoading: false,
    diffError: null,
    diffGeneration: 0,
  }),
  getters: {
    active(state): ReviewAnalysisRecord {
      return state.activeScopeKey === null ? state.transient : state.records[state.activeScopeKey] ?? state.transient
    },
  },
  actions: {
    clearFileDiffs(): void {
      this.fileDiffGeneration += 1
      this.fileDiffs = {}
      this.visibleDiffFileIds = []
    },
    async ensureFileDiff(fileId: string, retry = false): Promise<ReviewFileDiffRecord> {
      const analysis = this.active.analysis
      if (analysis === null) return { diff: null, loading: false, error: REVIEW_ANALYSIS_COPY.anchorDiffMissing }
      const cached = this.fileDiffs[fileId]
      if (cached !== undefined && !cached.loading && (!retry || cached.error === null)) return cached
      const scope = analysis.scope
      const scopeKey = reviewAnalysisScopeKey(scope)
      const generation = this.fileDiffGeneration
      const record: ReviewFileDiffRecord = { diff: null, loading: true, error: null }
      this.fileDiffs[fileId] = record
      try {
        const diff = await loadFileDiff(this, scope, fileId, generation,
          () => generation === this.fileDiffGeneration && this.activeScopeKey === scopeKey)
        if (diff === null) record.error = REVIEW_ANALYSIS_COPY.anchorDiffMissing
        else if (diff.context !== null && (diff.context.target.kind !== 'treeToTree'
          || diff.context.target.oldSha !== scope.baseOid || diff.context.target.newSha !== scope.headOid)) {
          record.error = REVIEW_ANALYSIS_COPY.anchorTargetMismatch
        } else record.diff = diff
      } catch (reason: unknown) {
        record.error = reviewAnalysisMessage(reason).message
      } finally {
        record.loading = false
        if (generation === this.fileDiffGeneration && this.activeScopeKey === scopeKey) this.fileDiffs[fileId] = { ...record }
      }
      return record
    },
    async requestVisibleFileDiffs(fileIds: readonly string[]): Promise<void> {
      this.visibleDiffFileIds = [...new Set(fileIds)]
      const previous = prefetchWorkers.get(this)
      if (previous !== undefined) return previous
      const run = async (): Promise<void> => {
        while (this.active.analysis !== null) {
          const files = this.active.analysis.files
          const next = this.visibleDiffFileIds.find(id => files.some(file => file.id === id) && this.fileDiffs[id] === undefined)
          if (next === undefined) return
          await this.ensureFileDiff(next)
        }
      }
      const worker = Promise.resolve().then(run).finally(() => {
        prefetchWorkers.delete(this)
        const files = this.active.analysis?.files ?? []
        if (this.visibleDiffFileIds.some(id => files.some(file => file.id === id) && this.fileDiffs[id] === undefined)) {
          return this.requestVisibleFileDiffs(this.visibleDiffFileIds)
        }
      })
      prefetchWorkers.set(this, worker)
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
        this.clearFileDiffs()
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
      this.clearFileDiffs()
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
        record.analysis = analysis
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
      this.clearFileDiffs()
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
        record.analysis = analysis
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
      const previousWrite = densityWrites.get(this)
      const saving = previousWrite === undefined ? write() : previousWrite.then(write)
      densityWrites.set(this, saving)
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
      const previous = expansionWrites.get(this)
      const saving = previous === undefined ? write() : previous.then(write)
      expansionWrites.set(this, saving)
      await saving
    },
    async selectAnchor(anchor: ReviewAnchor, fileId: string): Promise<void> {
      const analysis = this.active.analysis
      if (analysis === null) return
      const scope = analysis.scope
      const generation = ++this.diffGeneration
      const previousAnchor = this.selectedAnchor
      const previousDiff = this.selectedDiff
      this.selectedAnchor = anchor
      this.selectedDiff = null
      this.diffLoading = true
      this.diffError = null
      if (anchor.baseOid !== scope.baseOid || anchor.headOid !== scope.headOid) {
        this.diffLoading = false
        this.diffError = REVIEW_ANALYSIS_COPY.anchorScopeMismatch
        return
      }
      const file = analysis.files.find(file => file.id === fileId)
      if (previousDiff !== null && previousAnchor?.baseOid === scope.baseOid && previousAnchor.headOid === scope.headOid
        && file !== undefined && [previousDiff.newPath, previousDiff.oldPath].includes(file.path)
        && [file.path, file.previousPath].includes(anchor.filePath)) {
        this.selectedDiff = previousDiff
        this.diffLoading = false
        return
      }
      const record = await this.ensureFileDiff(fileId, true)
      if (generation !== this.diffGeneration || this.active.analysis === null
        || reviewAnalysisScopeKey(this.active.analysis.scope) !== reviewAnalysisScopeKey(scope)) return
      this.selectedDiff = record.diff
      this.diffError = record.error
      this.diffLoading = false
    },
  },
})
