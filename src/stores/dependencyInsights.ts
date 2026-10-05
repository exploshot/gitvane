import { defineStore } from 'pinia'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { UnlistenFn } from '@tauri-apps/api/event'
import * as api from '@/api/dependencyInsights'
import {
  ADVISORY_CORPUS_ERROR_EVENT, ADVISORY_CORPUS_STATUS_EVENT,
  dependencyEvidenceStatus, DEPENDENCY_INTEGRATION_COPY, DEPENDENCY_DETAIL_COPY,
  DEPENDENCY_GENERATION_INITIAL, DEPENDENCY_GENERATION_STEP, DEPENDENCY_EXACT_MATCH_COUNT,
} from '@/constants/dependencyInsights'
import type { DependencyTokenInteraction, DEPENDENCY_STATUS_COPY } from '@/constants/dependencyInsights'
import type {
  AdvisoryCorpusStatus, DependencyAnalysisScope, DependencyComparison, DependencyIdentity,
  DependencyInsight, DependencyInsightReport, IpcDependencyInsightsRefusal, SyncAdvisoryCorpusRequest,
} from '@/types/generated/bindings'

import { errorMessage } from '@/utils/ipcError'

export type DependencyViewStatus = keyof typeof DEPENDENCY_STATUS_COPY
export interface DependencySelection {
  target: api.DependencyRepositoryTarget
  scope: DependencyAnalysisScope
  identity: DependencyIdentity
  version: string | null
}
export interface DependencyLoad<T> {
  status: DependencyViewStatus
  data: T | null
  message: string | null
  refusal: IpcDependencyInsightsRefusal | null
}
interface DependencyState {
  selectionId: string
  selection: DependencySelection | null
  requestGeneration: number
  comparisonGeneration: number
  reportGeneration: number
  corpusGeneration: number
  corpusSyncGeneration: number
  detail: DependencyLoad<DependencyInsight>
  comparison: DependencyLoad<DependencyComparison>
  report: DependencyLoad<DependencyInsightReport>
  corpus: DependencyLoad<AdvisoryCorpusStatus>
}
function empty<T>(status: DependencyViewStatus = 'absent'): DependencyLoad<T> {
  return { status, data: null, message: null, refusal: null }
}
function failed<T>(reason: unknown): DependencyLoad<T> {
  const refusal = reason instanceof api.DependencyInsightsApiError && reason.ipcError.refusal?.kind === 'dependencyInsights'
    ? reason.ipcError.refusal.reason : null
  let status: DependencyViewStatus = 'failed'
  if (refusal === 'corpusAbsent' || refusal === 'advisorySourceUnconfigured') status = 'absent'
  if (refusal === 'corpusStaleBeyondHorizon') status = 'stale'
  if (refusal === 'onlineScanDisabled') status = 'offline'
  if (refusal === 'privateSourceNotTransmittable' || refusal === 'ecosystemDisabled') status = 'unsupported'
  if (refusal === 'advisoryRecordInvalid' || refusal === 'releasePayloadInvalid'
    || reason instanceof api.DependencyInsightsApiError && reason.ipcError.code === 'validation') status = 'invalid'
  return { status, data: null, refusal, message: errorMessage(reason, DEPENDENCY_DETAIL_COPY.failed) }
}
export function sameDependencyIdentity(left: DependencyIdentity, right: DependencyIdentity): boolean {
  return left.ecosystem === right.ecosystem && left.name === right.name && left.aliasOf === right.aliasOf
    && left.source === right.source && left.manifestPath === right.manifestPath && left.workspaceRoot === right.workspaceRoot
}
function snapshot(selection: DependencySelection): DependencySelection {
  const review = selection.target.review
  return {
    version: selection.version,
    target: {
      repoPath: selection.target.repoPath,
      review: review === null ? null : {
        connectionId: review.connectionId,
        remoteId: review.remoteId,
        fullPath: review.fullPath,
        number: review.number,
      },
    },
    scope: { ...selection.scope, ecosystems: [...selection.scope.ecosystems] },
    identity: { ...selection.identity },
  }
}
const corpusSubscriptions = new Map<object, () => void>()
const corpusStatusRequests = new WeakMap<object, Promise<void>>()
export function disposeDependencyInsightsEvents(): void {
  for (const stop of corpusSubscriptions.values()) stop()
}
import.meta.hot?.dispose(disposeDependencyInsightsEvents)
export const useDependencyInsightsStore = defineStore('dependencyInsights', {
  state: (): DependencyState => ({
    selectionId: crypto.randomUUID(), selection: null, requestGeneration: DEPENDENCY_GENERATION_INITIAL,
    comparisonGeneration: DEPENDENCY_GENERATION_INITIAL, reportGeneration: DEPENDENCY_GENERATION_INITIAL,
    corpusGeneration: DEPENDENCY_GENERATION_INITIAL,
    corpusSyncGeneration: DEPENDENCY_GENERATION_INITIAL,
    detail: empty(), comparison: empty(), report: empty(), corpus: empty(),
  }),
  actions: {
    startCorpusEvents(): void {
      if (!isTauri() || corpusSubscriptions.has(this)) return
      let active = true
      const unlisteners: UnlistenFn[] = []
      corpusSubscriptions.set(this, () => {
        active = false
        for (const unlisten of unlisteners) unlisten()
        corpusSubscriptions.delete(this)
      })
      void listen<unknown>(ADVISORY_CORPUS_STATUS_EVENT, () => {
        if (active) void this.loadCorpus()
      }).then(unlisten => {
        if (active) unlisteners.push(unlisten)
        else unlisten()
      }).catch(reason => {
        if (active) this.failCorpusSync(reason)
      })
      void listen<unknown>(ADVISORY_CORPUS_ERROR_EVENT, event => {
        if (active) this.failCorpusSync(event.payload)
      }).then(unlisten => {
        if (active) unlisteners.push(unlisten)
        else unlisten()
      }).catch(reason => {
        if (active) this.failCorpusSync(reason)
      })
    },
    stopCorpusEvents(): void {
      corpusSubscriptions.get(this)?.()
    },
    clearSelection(): void {
      this.requestGeneration += DEPENDENCY_GENERATION_STEP
      this.comparisonGeneration += DEPENDENCY_GENERATION_STEP
      this.reportGeneration += DEPENDENCY_GENERATION_STEP
      this.selection = null
      this.detail = empty()
      this.comparison = empty()
      this.report = empty()
    },
    async select(selection: DependencySelection, cachedInsight?: DependencyInsight): Promise<void> {
      this.clearSelection()
      const selected = snapshot(selection)
      const generation = this.requestGeneration
      const reportGeneration = this.reportGeneration
      selected.scope.selectionId = this.selectionId
      selected.scope.generation = generation
      this.selection = selected
      this.detail = empty('loading')
      try {
        const data = cachedInsight ?? await api.getDependencyInsight(selected.target, selected.scope, { identity: selected.identity, version: selected.version })
        if (generation !== this.requestGeneration || reportGeneration !== this.reportGeneration) return
        if (!sameDependencyIdentity(data.identity, selected.identity) || (data.resolved?.version ?? null) !== selected.version) {
          this.detail = { ...empty<DependencyInsight>('invalid'), message: DEPENDENCY_DETAIL_COPY.identityMismatch }
          return
        }
        const status = data.status === 'clear' && data.provenance.freshness !== 'fresh' ? data.provenance.freshness : data.status
        this.detail = { status, data, message: null, refusal: null }
      } catch (reason: unknown) {
        if (generation === this.requestGeneration && reportGeneration === this.reportGeneration) this.detail = failed(reason)
      }
    },
    async selectFromInteraction(target: api.DependencyRepositoryTarget, scope: DependencyAnalysisScope, interaction: DependencyTokenInteraction): Promise<void> {
      await this.select({ target, scope, identity: interaction.decoration.identity, version: interaction.decoration.version })
    },
    async compare(): Promise<void> {
      if (this.selection === null || this.selection.scope.baseRevision === null) {
        this.comparison = { ...empty<DependencyComparison>('unsupported'), message: DEPENDENCY_DETAIL_COPY.comparisonUnavailable }
        return
      }
      const selected = snapshot(this.selection)
      const selectionGeneration = this.requestGeneration
      const generation = this.comparisonGeneration + DEPENDENCY_GENERATION_STEP
      this.comparisonGeneration = generation
      this.comparison = empty('loading')
      try {
        const data = await api.compareDependencies(selected.target, selected.scope)
        if (selectionGeneration !== this.requestGeneration || generation !== this.comparisonGeneration) return
        this.comparison = { status: dependencyEvidenceStatus([...data.baseProvenance, ...data.headProvenance]), data, message: DEPENDENCY_DETAIL_COPY.comparisonEvidence, refusal: null }
      } catch (reason: unknown) {
        if (selectionGeneration === this.requestGeneration && generation === this.comparisonGeneration) this.comparison = failed(reason)
      }
    },
    async analyze(online = false): Promise<void> {
      if (this.selection === null) return
      const selected = snapshot(this.selection)
      const selectionGeneration = this.requestGeneration
      const generation = this.reportGeneration + DEPENDENCY_GENERATION_STEP
      this.reportGeneration = generation
      this.report = empty('loading')
      this.detail = empty('loading')
      try {
        const data = await (online ? api.scanDependenciesOnline : api.analyzeDependencies)(selected.target, selected.scope)
        if (selectionGeneration !== this.requestGeneration || generation !== this.reportGeneration) return
        this.report = { status: dependencyEvidenceStatus(data.provenance), data,
          message: data.truncated ? DEPENDENCY_INTEGRATION_COPY.truncated : null, refusal: null }
        const matches = data.insights.filter(row => sameDependencyIdentity(row.identity, selected.identity)
          && (row.resolved?.version ?? null) === selected.version)
        const row = matches[0]
        if (matches.length !== DEPENDENCY_EXACT_MATCH_COUNT || row === undefined) {
          this.detail = { ...empty<DependencyInsight>('invalid'), message: DEPENDENCY_DETAIL_COPY.identityMismatch }
          return
        }
        const detail = data.truncated ? { ...row, status: 'unknown' as const } : row
        const status = detail.status === 'clear' && detail.provenance.freshness !== 'fresh' ? detail.provenance.freshness : detail.status
        this.detail = { status, data: detail, message: this.report.message, refusal: null }
      } catch (reason: unknown) {
        if (selectionGeneration === this.requestGeneration && generation === this.reportGeneration) {
          this.report = failed(reason)
          this.detail = failed(reason)
        }
      }
    },
    loadCorpus(request: SyncAdvisoryCorpusRequest | null = null): Promise<void> {
      if (request !== null) return this.fetchCorpus(request)
      const pending = corpusStatusRequests.get(this)
      if (pending !== undefined) return pending
      const refresh = this.fetchCorpus(null).finally(() => corpusStatusRequests.delete(this))
      corpusStatusRequests.set(this, refresh)
      return refresh
    },
    async fetchCorpus(request: SyncAdvisoryCorpusRequest | null): Promise<void> {
      const generation = this.corpusGeneration + DEPENDENCY_GENERATION_STEP
      this.corpusGeneration = generation
      this.corpus = empty('loading')
      try {
        const data = await (request === null ? api.getAdvisoryCorpusStatus() : api.syncAdvisoryCorpus(request))
        if (generation !== this.corpusGeneration) return
        this.corpus = { status: data.provenance.freshness === 'fresh' ? 'unknown' : data.provenance.freshness, data, message: null, refusal: null }
        this.corpusSyncGeneration += DEPENDENCY_GENERATION_STEP
      } catch (reason: unknown) {
        if (generation === this.corpusGeneration) {
          this.corpus = failed(reason)
          this.corpusSyncGeneration += DEPENDENCY_GENERATION_STEP
        }
      }
    },
    failCorpusSync(reason: unknown): void {
      this.corpusGeneration += DEPENDENCY_GENERATION_STEP
      this.corpus = failed(reason)
      this.corpusSyncGeneration += DEPENDENCY_GENERATION_STEP
    },
  },
})
