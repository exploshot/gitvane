import { defineStore } from 'pinia'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { UnlistenFn } from '@tauri-apps/api/event'
import * as api from '@/api/dependencyInsights'
import {
  ADVISORY_CORPUS_ERROR_EVENT, ADVISORY_CORPUS_STATUS_EVENT,
  dependencyEvidenceStatus, DEPENDENCY_INTEGRATION_COPY, DEPENDENCY_DETAIL_COPY,
  DEPENDENCY_GENERATION_INITIAL, DEPENDENCY_GENERATION_STEP, DEPENDENCY_EXACT_MATCH_COUNT,
  DEPENDENCY_STATUS_COPY, DEPENDENCY_CORPUS_FAILURE_COPY, DEPENDENCY_RELEASE_COPY, DEPENDENCY_PAYLOAD_LIMITS,
  dependencyFailureReason,
} from '@/constants/dependencyInsights'
import type { DependencyTokenInteraction } from '@/constants/dependencyInsights'
import type {
  AdvisoryCorpusStatus, AdvisoryCorpusSyncOutcome, CorpusSyncFailure, EcosystemCorpusStatus, ScheduledCorpusSnapshot, DependencyAnalysisScope, DependencyComparison, DependencyIdentity,
  DependencyInsight, DependencyInsightReport, IpcDependencyInsightsRefusal, IpcError, SyncAdvisoryCorpusRequest,
} from '@/types/generated/bindings'

import { errorMessage, isSchedulerSaturated } from '@/utils/ipcError'
import { useMessagesStore } from '@/stores/messages'
import { useWorkspaceStore } from '@/stores/workspace'
import { mapDependencyDiff } from '@/utils/dependencyDiffMapping'
import type { DependencyDiffMappingInput } from '@/utils/dependencyDiffMapping'

export type DependencyViewStatus = keyof typeof DEPENDENCY_STATUS_COPY
type CorpusSyncRefusalStatus = Exclude<DependencyViewStatus, 'clear' | 'vulnerable' | 'unknown' | 'loading'>
type CorpusSyncOutcome = { kind: 'succeeded' } | { kind: 'refused'; status: CorpusSyncRefusalStatus }
export function corpusSyncRefusalStatus(outcome: CorpusSyncOutcome | null): CorpusSyncRefusalStatus | null {
  if (outcome === null) return null
  switch (outcome.kind) {
    case 'succeeded': return null
    case 'refused': return outcome.status
    default: {
      const exhaustive: never = outcome
      return exhaustive
    }
  }
}
export interface DependencySelection {
  target: api.DependencyRepositoryTarget
  scope: DependencyAnalysisScope
  identity: DependencyIdentity
  version: string | null
}
export interface DependencyDiffAnalysisInput extends DependencyDiffMappingInput {
  reviewTabId: string | null
  scope: DependencyAnalysisScope | null
  online: boolean
  onlineEnabled: boolean
  visible: { identity: DependencyIdentity; version: string | null }[]
  current: () => boolean
}
export interface DependencyDiffAnalysisResult {
  report: DependencyInsightReport | null
  target: api.DependencyRepositoryTarget | null
  status: DependencyViewStatus
  message: string | null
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
  schedulerGeneration: number
  schedulerFailed: boolean
  corpusSyncInFlight: boolean
  corpusSyncGeneration: number
  corpusSyncOutcome: CorpusSyncOutcome | null
  corpusSyncFailures: CorpusSyncFailure[]
  corpusEcosystems: EcosystemCorpusStatus[]
  detail: DependencyLoad<DependencyInsight>
  comparison: DependencyLoad<DependencyComparison>
  report: DependencyLoad<DependencyInsightReport>
  corpus: DependencyLoad<AdvisoryCorpusStatus>
}
function empty<T>(status: DependencyViewStatus = 'absent'): DependencyLoad<T> {
  return { status, data: null, message: null, refusal: null }
}
function failed<T>(reason: unknown): DependencyLoad<T> & { status: CorpusSyncRefusalStatus } {
  const ipcError: IpcError | null = reason instanceof api.DependencyInsightsApiError ? reason.ipcError
    : reason !== null && typeof reason === 'object' && 'code' in reason && 'refusal' in reason
      ? reason as IpcError : null
  const refusal = ipcError?.refusal?.kind === 'dependencyInsights' ? ipcError.refusal.reason : null
  let status: CorpusSyncRefusalStatus = 'failed'
  if (refusal === 'corpusAbsent' || refusal === 'advisorySourceUnconfigured') status = 'absent'
  if (refusal === 'corpusStaleBeyondHorizon') status = 'stale'
  if (refusal === 'onlineScanDisabled') status = 'offline'
  if (refusal === 'privateSourceNotTransmittable' || refusal === 'ecosystemDisabled') status = 'unsupported'
  if (refusal === 'advisoryRecordInvalid' || refusal === 'releasePayloadInvalid'
    || ipcError?.code === 'validation') status = 'invalid'
  return { status, data: null, refusal, message: errorMessage(reason, DEPENDENCY_DETAIL_COPY.failed) }
}
function publishLoadFailure(kind: 'detail' | 'comparison' | 'corpus', subject: string, message: string): void {
  useMessagesStore().add({ key: `dependency-${kind}:${subject}:failed`,
    identity: { kind: kind === 'corpus' ? 'dependency-corpus' : 'dependency-insight', subject: `${subject}:${kind}:failed` },
    severity: 'error', source: DEPENDENCY_DETAIL_COPY[kind === 'corpus' ? 'corpusLoading' : kind === 'comparison' ? 'comparisonLoading' : 'securityLoading'],
    text: message })
}
function publishInsight(insight: DependencyInsight, subject: string): void {
  const messages = useMessagesStore()
  const status = insight.status === 'clear' && insight.provenance.freshness !== 'fresh'
    ? insight.provenance.freshness : insight.status
  const detail = [insight.unsupportedReason, dependencyFailureReason(insight)].filter((value): value is string => value !== null).join('\n')
  if (status !== 'clear' || detail !== '') messages.add({ key: `dependency-insight:${subject}`,
    identity: { kind: 'dependency-insight', subject }, severity: 'warning',
    source: DEPENDENCY_DETAIL_COPY.security, text: DEPENDENCY_STATUS_COPY[status], detail: detail || undefined })
  else messages.dismissKey(`dependency-insight:${subject}`)
  if (insight.releases.state === 'offline' || insight.releases.state === 'unsupported') {
    messages.add({ key: `dependency-insight:${subject}:releases`,
      identity: { kind: 'dependency-insight', subject: `${subject}:releases` }, severity: 'warning',
      source: DEPENDENCY_DETAIL_COPY.releases, text: DEPENDENCY_RELEASE_COPY[insight.releases.state] })
  } else messages.dismissKey(`dependency-insight:${subject}:releases`)
}
function publishPopoverInsight(insight: DependencyInsight, subject: string): void {
  const status = insight.status === 'clear' && insight.provenance.freshness !== 'fresh'
    ? insight.provenance.freshness : insight.status
  const detail = [insight.unsupportedReason, dependencyFailureReason(insight)].filter((value): value is string => value !== null).join('\n')
  if (status !== 'clear' || detail !== '') useMessagesStore().add({ key: `dependency-popover:${subject}`,
    identity: { kind: 'dependency-popover', subject }, severity: 'warning',
    source: DEPENDENCY_DETAIL_COPY.security, text: DEPENDENCY_STATUS_COPY[status], detail: detail || undefined })
  if (insight.releases.state === 'offline' || insight.releases.state === 'unsupported') useMessagesStore().add({
    key: `dependency-popover:${subject}:releases`, identity: { kind: 'dependency-popover', subject: `${subject}:releases` },
    severity: 'warning', source: DEPENDENCY_DETAIL_COPY.releases, text: DEPENDENCY_RELEASE_COPY[insight.releases.state] })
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

function dependencySubject(selection: DependencySelection): string {
  return JSON.stringify([selection.target, selection.scope.headRevision, selection.scope.baseRevision,
    selection.scope.ecosystems, selection.identity, selection.version])
}
const corpusEventsKey: unique symbol = Symbol.for('gitvane.dependencyInsights.corpusEvents') as never
const corpusStatusRequestKey: unique symbol = Symbol.for('gitvane.dependencyInsights.corpusStatusRequest') as never
const corpusSyncRequestKey: unique symbol = Symbol.for('gitvane.dependencyInsights.corpusSyncRequest') as never
const corpusDisposeWrappedKey: unique symbol = Symbol.for('gitvane.dependencyInsights.corpusDisposeWrapped') as never
type CorpusRuntime = {
  [corpusEventsKey]?: () => void
  [corpusStatusRequestKey]?: Promise<void>
  [corpusSyncRequestKey]?: Promise<void>
  [corpusDisposeWrappedKey]?: boolean
}
type CorpusEventStore = { startCorpusEvents(): void; stopCorpusEvents(): void }
const liveCorpusStores: Set<CorpusEventStore> = import.meta.hot?.data?.corpusStores ?? new Set<CorpusEventStore>()
const reportedDiffMappings = new WeakMap<DependencyInsightReport, Set<string>>()
const silentDiffStatuses: ReadonlySet<DependencyViewStatus> = new Set(['clear', 'absent'])
type CorpusHotModule = {
  dispose(callback: () => void): void
  accept(callback: () => void): void
}
export function bindCorpusHotLifecycle(
  hot: CorpusHotModule | undefined,
  stores: Set<CorpusEventStore>,
): void {
  hot?.dispose(() => {
    for (const store of stores) store.stopCorpusEvents()
  })
  hot?.accept(() => {
    for (const store of stores) store.startCorpusEvents()
  })
}
export const useDependencyInsightsStore = defineStore('dependencyInsights', {
  state: (): DependencyState => ({
    selectionId: crypto.randomUUID(), selection: null, requestGeneration: DEPENDENCY_GENERATION_INITIAL,
    comparisonGeneration: DEPENDENCY_GENERATION_INITIAL, reportGeneration: DEPENDENCY_GENERATION_INITIAL,
    corpusGeneration: DEPENDENCY_GENERATION_INITIAL,
    schedulerGeneration: DEPENDENCY_GENERATION_INITIAL,
    schedulerFailed: false,
    corpusSyncInFlight: false,
    corpusSyncGeneration: DEPENDENCY_GENERATION_INITIAL,
    corpusSyncOutcome: null,
    corpusSyncFailures: [], corpusEcosystems: [],
    detail: empty(), comparison: empty(), report: empty(), corpus: empty(),
  }),
  actions: {
    async analyzeDiff(input: DependencyDiffAnalysisInput): Promise<DependencyDiffAnalysisResult | null> {
      const subject = JSON.stringify([input.repoPath, input.scope?.headRevision, input.path])
      let report: DependencyInsightReport | null = null
      let target: api.DependencyRepositoryTarget | null = null
      let status: DependencyViewStatus = 'failed'
      let message: string | null = null
      try {
        if (input.online && !input.onlineEnabled) {
          status = 'offline'
          message = DEPENDENCY_INTEGRATION_COPY.onlineDisabled
        } else if (input.scope === null) {
          status = 'unsupported'
          message = DEPENDENCY_INTEGRATION_COPY.repositoryUnavailable
        } else {
          if (input.reviewTabId !== null || input.repoPath === null) {
            const tab = useWorkspaceStore().tabs.find(item => item.id === input.reviewTabId)
            if (tab === undefined || tab.kind !== 'review' || tab.reviewSource !== 'provider') {
              status = 'unsupported'
              message = DEPENDENCY_INTEGRATION_COPY.repositoryUnavailable
            } else {
              target = { repoPath: null, review: {
                connectionId: tab.review.connectionId, remoteId: tab.review.remoteId,
                fullPath: tab.review.fullPath, number: tab.review.number,
              } }
            }
          } else {
            if (input.repoPath.length === 0 || input.repoPath.length > DEPENDENCY_PAYLOAD_LIMITS.path
              || input.repoPath.includes('\0')) {
              throw new api.DependencyInsightsApiError({ code: 'validation', message: DEPENDENCY_INTEGRATION_COPY.repositoryUnavailable })
            }
            target = { repoPath: input.repoPath, review: null }
          }
          if (target !== null) {
            const result = input.online
              ? await api.scanDependenciesOnline(target, input.scope, input.visible)
              : await api.analyzeDependencies(target, input.scope)
            if (!input.current()) return null
            if (result.scope.selectionId !== input.scope.selectionId || result.scope.generation !== input.scope.generation
              || result.scope.headRevision !== input.scope.headRevision || result.scope.baseRevision !== input.scope.baseRevision
              || result.scope.ecosystems.join() !== input.scope.ecosystems.join()) {
              status = 'invalid'
              message = DEPENDENCY_INTEGRATION_COPY.repositoryUnavailable
            } else {
              report = result
              message = result.truncated ? DEPENDENCY_INTEGRATION_COPY.truncated : null
              status = corpusSyncRefusalStatus(this.corpusSyncOutcome) ?? dependencyEvidenceStatus(result.provenance)
            }
          }
        }
      } catch (reason: unknown) {
        if (!input.current()) return null
        message = errorMessage(reason, DEPENDENCY_INTEGRATION_COPY.repositoryUnavailable)
        status = reason instanceof api.DependencyInsightsApiError && reason.ipcError.code === 'validation' ? 'invalid' : 'failed'
      }
      if (!input.current()) return null
      if (message !== null) useMessagesStore().add({ key: `dependency-diff:${subject}:failure`,
        identity: { kind: 'dependency-insight', subject: `${subject}:diff-failure` },
        severity: 'error', source: DEPENDENCY_STATUS_COPY.loading, text: message })
      else if (!silentDiffStatuses.has(status)) {
        useMessagesStore().add({ key: `dependency-diff:${subject}:status`,
          identity: { kind: 'dependency-insight', subject: `${subject}:diff-status` },
          severity: 'warning', source: DEPENDENCY_STATUS_COPY.loading, text: DEPENDENCY_STATUS_COPY[status] })
      }
      return { report, target, status, message }
    },
    mapDiff(data: DependencyInsightReport | null, input: DependencyDiffMappingInput): ReturnType<typeof mapDependencyDiff> {
      const result = mapDependencyDiff(data, input, corpusSyncRefusalStatus(this.corpusSyncOutcome) !== null)
      if (data !== null) {
        const subject = JSON.stringify([input.repoPath, input.headRevision, input.path])
        const reported = reportedDiffMappings.get(data) ?? new Set<string>()
        if (!result.incomplete) reported.delete(subject)
        else if (!reported.has(subject)) {
          reported.add(subject)
          reportedDiffMappings.set(data, reported)
          const identity = { kind: 'dependency-insight' as const, subject: `${subject}:diff-mapping` }
          useMessagesStore().add({ key: `dependency-diff:${subject}:mapping`, identity,
            severity: 'warning', source: DEPENDENCY_INTEGRATION_COPY.history, text: DEPENDENCY_INTEGRATION_COPY.spanUnavailable })
        }
      }
      return result
    },
    async loadPopover(subject: string, identity: DependencyIdentity, version: string | null,
      fetchInsight: (identity: DependencyIdentity, version: string | null) => Promise<DependencyInsight>,
      isCurrent: () => boolean,
    ): Promise<{ kind: 'ready'; insight: DependencyInsight } | { kind: 'invalid' | 'failed' | 'stale' }> {
      try {
        const insight = await fetchInsight(identity, version)
        if (!isCurrent()) return { kind: 'stale' }
        if (!sameDependencyIdentity(insight.identity, identity) || (insight.resolved?.version ?? null) !== version) {
          useMessagesStore().add({ key: `dependency-popover:${subject}`,
            identity: { kind: 'dependency-popover', subject }, severity: 'error',
            source: DEPENDENCY_DETAIL_COPY.security, text: DEPENDENCY_DETAIL_COPY.identityMismatch })
          return { kind: 'invalid' }
        }
        publishPopoverInsight(insight, subject)
        return { kind: 'ready', insight }
      } catch (reason: unknown) {
        if (!isCurrent()) return { kind: 'stale' }
        useMessagesStore().add({ key: `dependency-popover:${subject}`,
          identity: { kind: 'dependency-popover', subject }, severity: 'error',
          source: DEPENDENCY_DETAIL_COPY.security, text: errorMessage(reason, DEPENDENCY_DETAIL_COPY.failed) })
        return { kind: 'failed' }
      }
    },
    startCorpusEvents(): void {
      const runtime = this as typeof this & CorpusRuntime
      if (!isTauri() || runtime[corpusEventsKey] !== undefined) return
      let active = true
      const unlisteners: UnlistenFn[] = []
      const stop = () => {
        if (!active) return
        active = false
        for (const unlisten of unlisteners) unlisten()
        delete runtime[corpusEventsKey]
      }
      runtime[corpusEventsKey] = stop
      liveCorpusStores.add(this)
      if (runtime[corpusDisposeWrappedKey] !== true) {
        const dispose = this.$dispose.bind(this)
        this.$dispose = () => {
          this.stopCorpusEvents()
          this.corpusGeneration += DEPENDENCY_GENERATION_STEP
          runtime[corpusStatusRequestKey] = undefined
          runtime[corpusSyncRequestKey] = undefined
          liveCorpusStores.delete(this)
          dispose()
        }
        runtime[corpusDisposeWrappedKey] = true
      }
      void (async () => {
        const stopStatus = await listen<unknown>(ADVISORY_CORPUS_STATUS_EVENT, event => {
          if (active) this.receiveScheduledCorpus(event.payload)
        })
        if (!active) { stopStatus(); return }
        unlisteners.push(stopStatus)
        const stopError = await listen<unknown>(ADVISORY_CORPUS_ERROR_EVENT, event => {
          if (active) this.receiveScheduledCorpus(event.payload)
        })
        if (!active) { stopError(); return }
        unlisteners.push(stopError)
        const snapshot = await api.getScheduledAdvisoryCorpusStatus()
        if (active && snapshot !== null) this.applyScheduledCorpus(snapshot)
      })().catch(reason => {
        if (active) { stop(); this.publishCorpusSyncFailure(reason) }
      })
    },
    stopCorpusEvents(): void {
      (this as typeof this & CorpusRuntime)[corpusEventsKey]?.()
    },
    receiveScheduledCorpus(payload: unknown): void {
      try {
        this.applyScheduledCorpus(api.validateScheduledCorpusSnapshot(payload))
      } catch (reason: unknown) {
        this.publishCorpusSyncFailure(reason)
      }
    },
    applyScheduledCorpus(snapshot: ScheduledCorpusSnapshot): void {
      if (snapshot.generation <= this.schedulerGeneration) return
      this.schedulerGeneration = snapshot.generation
      if (isSchedulerSaturated(snapshot.error)) return
      this.schedulerFailed = snapshot.error !== null
      if (snapshot.error !== null) {
        const failure = failed(snapshot.error).message
        if (failure !== null) useMessagesStore().add({ key: 'dependency-corpus:scheduled', severity: 'error', source: DEPENDENCY_INTEGRATION_COPY.title, text: failure })
      } else {
        useMessagesStore().dismissKey('dependency-corpus:scheduled')
        useMessagesStore().dismissKey('dependency-corpus:sync:failed')
      }
      this.completeCorpusSync(snapshot.error === null
        ? { kind: 'succeeded' } : { kind: 'refused', status: failed(snapshot.error).status })
      if (snapshot.outcome !== null) {
        this.acceptCorpusSync(snapshot.outcome)
      } else {
        this.corpusSyncFailures = []
        this.corpusEcosystems = []
        this.corpus = failed(snapshot.error)
      }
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
          publishLoadFailure('detail', dependencySubject(selected), DEPENDENCY_DETAIL_COPY.identityMismatch)
          return
        }
        const status = data.status === 'clear' && data.provenance.freshness !== 'fresh' ? data.provenance.freshness : data.status
        this.detail = { status, data, message: null, refusal: null }
        useMessagesStore().dismissKey(`dependency-detail:${dependencySubject(selected)}:failed`)
        publishInsight(data, dependencySubject(selected))
      } catch (reason: unknown) {
        if (generation === this.requestGeneration && reportGeneration === this.reportGeneration) {
          this.detail = failed(reason)
          if (this.detail.message !== null) publishLoadFailure('detail', dependencySubject(selected), this.detail.message)
        }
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
        useMessagesStore().dismissKey(`dependency-comparison:${dependencySubject(selected)}:failed`)
      } catch (reason: unknown) {
        if (selectionGeneration === this.requestGeneration && generation === this.comparisonGeneration) {
          this.comparison = failed(reason)
          if (this.comparison.message !== null) publishLoadFailure('comparison', dependencySubject(selected), this.comparison.message)
        }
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
        const data = online
          ? await api.scanDependenciesOnline(selected.target, selected.scope, [{ identity: selected.identity, version: selected.version }])
          : await api.analyzeDependencies(selected.target, selected.scope)
        if (selectionGeneration !== this.requestGeneration || generation !== this.reportGeneration) return
        this.report = { status: dependencyEvidenceStatus(data.provenance), data,
          message: data.truncated ? DEPENDENCY_INTEGRATION_COPY.truncated : null, refusal: null }
        const matches = data.insights.filter(row => sameDependencyIdentity(row.identity, selected.identity)
          && (row.resolved?.version ?? null) === selected.version)
        const row = matches[0]
        if (matches.length !== DEPENDENCY_EXACT_MATCH_COUNT || row === undefined) {
          this.detail = { ...empty<DependencyInsight>('invalid'), message: DEPENDENCY_DETAIL_COPY.identityMismatch }
          publishLoadFailure('detail', dependencySubject(selected), DEPENDENCY_DETAIL_COPY.identityMismatch)
          return
        }
        const detail = data.truncated ? { ...row, status: 'unknown' as const } : row
        const status = detail.status === 'clear' && detail.provenance.freshness !== 'fresh' ? detail.provenance.freshness : detail.status
        this.detail = { status, data: detail, message: this.report.message, refusal: null }
        useMessagesStore().dismissKey(`dependency-detail:${dependencySubject(selected)}:failed`)
        if (!data.truncated) publishInsight(detail, dependencySubject(selected))
      } catch (reason: unknown) {
        if (selectionGeneration === this.requestGeneration && generation === this.reportGeneration) {
          this.report = failed(reason)
          this.detail = failed(reason)
          if (this.detail.message !== null) publishLoadFailure('detail', dependencySubject(selected), this.detail.message)
        }
      }
    },
    loadCorpus(request: SyncAdvisoryCorpusRequest | null = null): Promise<void> {
      if (request !== null) {
        const runtime = this as typeof this & CorpusRuntime
        const pending = runtime[corpusSyncRequestKey]
        if (pending !== undefined) return pending
        this.corpusSyncInFlight = true
        const sync = this.fetchCorpus(request).finally(() => {
          if (runtime[corpusSyncRequestKey] === sync) runtime[corpusSyncRequestKey] = undefined
          this.corpusSyncInFlight = false
        })
        runtime[corpusSyncRequestKey] = sync
        return sync
      }
      return this.refreshCorpus(false)
    },
    refreshCorpus(completedSync: boolean): Promise<void> {
      const runtime = this as typeof this & CorpusRuntime
      const pending = runtime[corpusStatusRequestKey]
      if (pending !== undefined && !completedSync) return pending
      const refresh = this.fetchCorpus(null, completedSync).finally(() => {
        if (runtime[corpusStatusRequestKey] === refresh) {
          runtime[corpusStatusRequestKey] = undefined
        }
      })
      runtime[corpusStatusRequestKey] = refresh
      return refresh
    },
    async fetchCorpus(request: SyncAdvisoryCorpusRequest | null, supersedeSync = false): Promise<void> {
      const statusDuringSync = request === null && this.corpusSyncInFlight && !supersedeSync
      const generation = this.corpusGeneration + (statusDuringSync ? 0 : DEPENDENCY_GENERATION_STEP)
      if (!statusDuringSync) {
        this.corpusGeneration = generation
        this.corpus = empty('loading')
      }
      try {
        const result = await (request === null ? api.getAdvisoryCorpusStatus() : api.syncAdvisoryCorpus(request))
        if (generation !== this.corpusGeneration) return
        this.schedulerFailed = false
        if (request !== null) {
          this.completeCorpusSync()
          this.acceptCorpusSync(result as AdvisoryCorpusSyncOutcome)
          useMessagesStore().dismissKey('dependency-corpus:sync:failed')
        } else {
          const data = result as AdvisoryCorpusStatus
          this.corpusSyncFailures = []
          this.corpusEcosystems = []
          this.corpus = { status: data.provenance.freshness === 'fresh' ? 'unknown' : data.provenance.freshness, data, message: null, refusal: null }
          if (data.provenance.freshness !== 'fresh') useMessagesStore().add({ key: 'dependency-corpus:status',
            identity: { kind: 'dependency-corpus', subject: 'status' }, severity: 'warning',
            source: DEPENDENCY_DETAIL_COPY.corpusLoading, text: DEPENDENCY_DETAIL_COPY[data.provenance.freshness] })
          else useMessagesStore().dismissKey('dependency-corpus:status')
          useMessagesStore().dismissKey('dependency-corpus:status:failed')
        }
      } catch (reason: unknown) {
        if (request === null && generation === this.corpusGeneration) {
          this.corpus = failed(reason)
          if (this.corpus.message !== null) publishLoadFailure('corpus', 'status', this.corpus.message)
        } else if (request !== null) {
          if (generation === this.corpusGeneration) {
            const failure = failed<AdvisoryCorpusStatus>(reason)
            this.completeCorpusSync({ kind: 'refused', status: failure.status })
            this.corpusSyncFailures = []
            this.corpusEcosystems = []
            this.corpus = failure
            if (failure.message !== null) publishLoadFailure('corpus', 'sync', failure.message)
          }
        }
      }
    },
    publishCorpusSyncFailure(reason: unknown): void {
      const runtime = this as typeof this & CorpusRuntime
      const failure = failed<AdvisoryCorpusStatus>(reason)
      this.completeCorpusSync({ kind: 'refused', status: failure.status })
      this.corpusSyncFailures = []
      this.corpusEcosystems = []
      runtime[corpusStatusRequestKey] = undefined
      this.corpus = failure
      if (failure.message !== null) publishLoadFailure('corpus', 'sync', failure.message)
    },
    completeCorpusSync(outcome: CorpusSyncOutcome = { kind: 'succeeded' }): void {
      this.corpusGeneration += DEPENDENCY_GENERATION_STEP
      this.corpusSyncGeneration += DEPENDENCY_GENERATION_STEP
      this.corpusSyncOutcome = outcome
    },
    acceptCorpusSync(outcome: AdvisoryCorpusSyncOutcome): void {
      this.corpusSyncFailures = outcome.failures
      this.corpusEcosystems = outcome.ecosystems
      const messages = useMessagesStore()
      const warned = new Set<string>()
      for (const failure of outcome.failures) {
        warned.add(failure.ecosystem)
        useMessagesStore().add({ key: `dependency-corpus:${failure.ecosystem}`,
          identity: { kind: 'dependency-corpus', subject: failure.ecosystem }, severity: 'warning',
          source: DEPENDENCY_DETAIL_COPY.corpusLoading, text: DEPENDENCY_CORPUS_FAILURE_COPY[failure.reason],
          detail: failure.message })
      }
      for (const ecosystem of outcome.ecosystems) {
        if (ecosystem.status.provenance.freshness === 'fresh'
          || outcome.failures.some(failure => failure.ecosystem === ecosystem.ecosystem)) continue
        warned.add(ecosystem.ecosystem)
        useMessagesStore().add({ key: `dependency-corpus:${ecosystem.ecosystem}`,
          identity: { kind: 'dependency-corpus', subject: ecosystem.ecosystem }, severity: 'warning',
          source: DEPENDENCY_DETAIL_COPY.corpusLoading,
          text: DEPENDENCY_DETAIL_COPY[ecosystem.status.provenance.freshness] })
      }
      for (const ecosystem of outcome.ecosystems) {
        if (!warned.has(ecosystem.ecosystem)) messages.dismissKey(`dependency-corpus:${ecosystem.ecosystem}`)
      }
      const data = outcome.status
      this.corpus = { status: outcome.failures.length > 0 || data.provenance.freshness === 'fresh'
        ? 'unknown' : data.provenance.freshness, data, message: null, refusal: null }
    },
  },
})
if (import.meta.hot?.data !== undefined) {
  import.meta.hot.data.corpusStores = liveCorpusStores
  bindCorpusHotLifecycle(import.meta.hot, liveCorpusStores)
}
