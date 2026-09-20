import { defineStore } from 'pinia'

import {
  analyzePullRequest,
  getReviewAnalysis,
  getReviewDensity,
  getReviewFileDiff,
  getReviewNodeExpansions,
  setReviewDensity,
  setReviewNodeExpanded,
} from '@/api/reviewAnalysis'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import type {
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

export interface ReviewAnalysisRecord {
  analysis: ReviewAnalysis | null
  density: ReviewDensity
  expandedNodes: ReviewNodeId[]
  loading: boolean
  analyzing: boolean
  error: string | null
}

interface ReviewAnalysisState {
  records: Record<string, ReviewAnalysisRecord>
  activeKey: string | null
  activeScopeKey: string | null
  transient: ReviewAnalysisRecord
  requestGeneration: number
  selectedDiff: DiffFile | null
  selectedAnchor: ReviewAnchor | null
  diffLoading: boolean
  diffError: string | null
  diffGeneration: number
}

function message(reason: unknown): string {
  return reason instanceof Error ? reason.message : REVIEW_ANALYSIS_COPY.loadFailed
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
    expandedNodes: [],
    loading: false,
    analyzing: false,
    error: null,
  }
}

export const useReviewAnalysisStore = defineStore('reviewAnalysis', {
  state: (): ReviewAnalysisState => ({
    records: {},
    activeKey: null,
    activeScopeKey: null,
    transient: emptyRecord(),
    requestGeneration: 0,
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
    activate(scope: ReviewAnalysisScope): ReviewAnalysisRecord {
      const key = reviewAnalysisScopeKey(scope)
      if (this.activeScopeKey !== null && this.activeScopeKey !== key) this.clearSelectedDiff()
      this.activeScopeKey = key
      return this.records[key] ??= emptyRecord()
    },
    async restorePreferences(scope: ReviewAnalysisScope, key: string, generation: number): Promise<void> {
      const record = this.activate(scope)
      try {
        const [density, expandedNodes] = await Promise.all([
          getReviewDensity(scope.providerAccountId),
          getReviewNodeExpansions(scope),
        ])
        if (!this.isCurrent(key, generation) || this.activeScopeKey !== reviewAnalysisScopeKey(scope)) return
        if (density !== null) record.density = density
        record.expandedNodes = expandedNodes ?? []
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation) && this.activeScopeKey === reviewAnalysisScopeKey(scope)) record.error = message(reason)
      }
    },
    async load(review: WorkspaceReview, headOid: string | null): Promise<void> {
      const key = reviewKey(review, headOid)
      const generation = ++this.requestGeneration
      this.activeKey = key
      this.activeScopeKey = null
      this.clearSelectedDiff()
      this.transient = { ...emptyRecord(), loading: true }
      try {
        const analysis = await getReviewAnalysis(review)
        if (!this.isCurrent(key, generation)) return
        if (analysis === null) {
          this.transient.loading = false
          return
        }
        if (headOid !== null && analysis.scope.headOid !== headOid) {
          this.transient.loading = false
          this.transient.error = REVIEW_ANALYSIS_COPY.loadFailed
          return
        }
        const record = this.activate(analysis.scope)
        record.analysis = analysis
        record.loading = false
        record.error = null
        await this.restorePreferences(analysis.scope, key, generation)
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation)) {
          this.transient.loading = false
          this.transient.error = message(reason)
        }
      }
    },
    async analyze(review: WorkspaceReview, headOid: string): Promise<void> {
      const key = reviewKey(review, headOid)
      const generation = ++this.requestGeneration
      this.activeKey = key
      this.activeScopeKey = null
      this.clearSelectedDiff()
      const pending = emptyRecord()
      pending.analyzing = true
      this.transient = pending
      try {
        const analysis = await analyzePullRequest(review)
        if (!this.isCurrent(key, generation)) return
        if (analysis.scope.headOid !== headOid) {
          pending.analyzing = false
          pending.error = REVIEW_ANALYSIS_COPY.stale
          return
        }
        const record = this.activate(analysis.scope)
        record.analysis = analysis
        record.error = null
        record.analyzing = false
        await this.restorePreferences(analysis.scope, key, generation)
      } catch (reason: unknown) {
        if (this.isCurrent(key, generation)) {
          pending.error = message(reason)
          pending.analyzing = false
        }
      }
    },
    async updateDensity(request: SetReviewDensityRequest): Promise<void> {
      const scopeKey = this.activeScopeKey
      const record = this.active
      if (scopeKey === null || record.analysis === null || record.analysis.scope.providerAccountId !== request.providerAccountId) return
      try {
        const density = await setReviewDensity(request)
        if (this.activeScopeKey === scopeKey) record.density = density
      } catch (reason: unknown) {
        if (this.activeScopeKey === scopeKey) record.error = message(reason)
      }
    },
    async updateNodeExpanded(request: SetReviewNodeExpandedRequest): Promise<void> {
      const scopeKey = this.activeScopeKey
      const record = this.active
      if (scopeKey === null || record.analysis === null || reviewAnalysisScopeKey(request.scope) !== scopeKey) return
      try {
        const expandedNodes = await setReviewNodeExpanded(request)
        if (this.activeScopeKey === scopeKey) record.expandedNodes = expandedNodes
      } catch (reason: unknown) {
        if (this.activeScopeKey === scopeKey) record.error = message(reason)
      }
    },
    async selectAnchor(anchor: ReviewAnchor, fileId: string): Promise<void> {
      const analysis = this.active.analysis
      if (analysis === null) return
      const scope = analysis.scope
      if (anchor.baseOid !== scope.baseOid || anchor.headOid !== scope.headOid) return
      const generation = ++this.diffGeneration
      this.selectedAnchor = anchor
      this.selectedDiff = null
      this.diffLoading = true
      this.diffError = null
      try {
        const diff = await getReviewFileDiff(scope, fileId)
        if (generation !== this.diffGeneration || this.active.analysis === null
          || reviewAnalysisScopeKey(this.active.analysis.scope) !== reviewAnalysisScopeKey(scope)) return
        if (diff === null) return
        const target = diff.context?.target
        if (target?.kind !== 'treeToTree' || target.oldSha !== scope.baseOid || target.newSha !== scope.headOid) return
        this.selectedDiff = diff
      } catch (reason: unknown) {
        if (generation === this.diffGeneration) this.diffError = message(reason)
      } finally {
        if (generation === this.diffGeneration) this.diffLoading = false
      }
    },
  },
})
