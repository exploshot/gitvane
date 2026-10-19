import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import * as api from '@/api/dependencyInsights'
import { bindCorpusHotLifecycle, useDependencyInsightsStore } from '@/stores/dependencyInsights'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { advisoryCorpusStatus, dependencyInsight, dependencyScope, dependencySelection, dependencyComparison, deferred,
  FIRST_SCHEDULER_GENERATION, NEXT_SCHEDULER_GENERATION, scheduledCorpusSnapshot, corpusSyncOutcome, partialCorpusSyncOutcome } from '@/api/__tests__/dependencyInsightsFixtures'
import { ADVISORY_CORPUS_ERROR_EVENT, ADVISORY_CORPUS_STATUS_EVENT, DEPENDENCY_GENERATION_STEP, DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DEPENDENCY_STATUS_COPY, dependencyEvidenceStatus } from '@/constants/dependencyInsights'
import type { AdvisoryCorpusStatus, AdvisoryCorpusSyncOutcome, DependencyComparison, DependencyInsight, DependencyInsightReport, IpcDependencyInsightsRefusal, ScheduledCorpusSnapshot } from '@/types/generated/bindings'

const STATUS_TIMESTAMP_STEP_MILLIS = 1
function validatedSnapshot(snapshot: ScheduledCorpusSnapshot): ScheduledCorpusSnapshot {
  expect(api.validateScheduledCorpusSnapshot(snapshot)).toEqual(snapshot)
  return snapshot
}
const tauri = vi.hoisted(() => ({ isTauri: vi.fn(), listen: vi.fn() }))
vi.mock('@tauri-apps/api/core', async importOriginal => ({ ...await importOriginal<typeof import('@tauri-apps/api/core')>(), isTauri: tauri.isTauri }))
vi.mock('@tauri-apps/api/event', async importOriginal => ({ ...await importOriginal<typeof import('@tauri-apps/api/event')>(), listen: tauri.listen }))
vi.mock('@/constants/dependencyInsights', async importOriginal => {
  const actual = await importOriginal<typeof import('@/constants/dependencyInsights')>()
  return { ...actual, dependencyEvidenceStatus: vi.fn(actual.dependencyEvidenceStatus) }
})
vi.mock('@/api/dependencyInsights', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/api/dependencyInsights')>(),
  getDependencyInsight: vi.fn(), compareDependencies: vi.fn(), getAdvisoryCorpusStatus: vi.fn(), syncAdvisoryCorpus: vi.fn(),
  getScheduledAdvisoryCorpusStatus: vi.fn(),
  analyzeDependencies: vi.fn(), scanDependenciesOnline: vi.fn(),
}))
beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  tauri.isTauri.mockReturnValue(false)
  vi.mocked(api.getScheduledAdvisoryCorpusStatus).mockResolvedValue(null)
})

describe('dependencyInsights store', () => {
  it('dismisses a detail failure when the same selection loads', async () => {
    const selection = dependencySelection()
    vi.mocked(api.getDependencyInsight).mockRejectedValueOnce(new Error('detail unavailable'))
      .mockResolvedValueOnce(dependencyInsight())
    const store = useDependencyInsightsStore()
    await store.select(selection)
    expect(useMessagesStore().items.some(item => item.text === 'detail unavailable')).toBe(true)
    await store.select(selection)
    expect(store.detail.data).toEqual(dependencyInsight())
    expect(useMessagesStore().items.some(item => item.text === 'detail unavailable')).toBe(false)
  })

  it('does not publish a warning for a clear dependency diff analysis', async () => {
    const scope = { ...dependencyScope, selectionId: 'clear-diff' }
    const insight = dependencyInsight()
    vi.mocked(api.analyzeDependencies).mockResolvedValue({ schemaVersion: DEPENDENCY_INSIGHTS_SCHEMA_VERSION, scope, insights: [insight],
      provenance: [{ ecosystem: insight.identity.ecosystem, provenance: insight.provenance }], truncated: false })
    vi.mocked(dependencyEvidenceStatus).mockReturnValueOnce('clear' as never)
    const result = await useDependencyInsightsStore().analyzeDiff({ repoPath: '/repo', reviewTabId: null,
      headRevision: scope.headRevision, path: 'package.json', hunks: [], scope,
      online: false, onlineEnabled: false, visible: [], current: () => true })
    expect(api.analyzeDependencies).toHaveBeenCalledTimes(1)
    expect(result?.status).toBe('clear')
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('publishes a non-clear dependency diff warning from the owning store', async () => {
    const scope = { ...dependencyScope, selectionId: 'stale-diff' }
    const insight = dependencyInsight()
    vi.mocked(api.analyzeDependencies).mockResolvedValue({ schemaVersion: DEPENDENCY_INSIGHTS_SCHEMA_VERSION, scope, insights: [insight],
      provenance: [{ ecosystem: insight.identity.ecosystem, provenance: insight.provenance }], truncated: false })
    vi.mocked(dependencyEvidenceStatus).mockReturnValueOnce('stale' as never)
    const result = await useDependencyInsightsStore().analyzeDiff({ repoPath: '/repo', reviewTabId: null,
      headRevision: scope.headRevision, path: 'package.json', hunks: [], scope,
      online: false, onlineEnabled: false, visible: [], current: () => true })
    expect(result?.status).toBe('stale')
    expect(useMessagesStore().items.map(item => [item.severity, item.text])).toEqual([['warning', DEPENDENCY_STATUS_COPY.stale]])
  })
  it('registers each module HMR disposal before listeners start', () => {
    const stores = new Set<{ stopCorpusEvents(): void; startCorpusEvents(): void }>()
    const callbacks: Array<{ dispose?: () => void; accept?: () => void }> = []
    let stops = 0
    let starts = 0
    const module = () => {
      const callbacksForModule: { dispose?: () => void; accept?: () => void } = {}
      bindCorpusHotLifecycle({
        dispose: callback => { callbacksForModule.dispose = callback },
        accept: callback => { callbacksForModule.accept = callback },
      }, stores)
      callbacks.push(callbacksForModule)
    }
    module()
    expect(callbacks[0]?.dispose).toBeTypeOf('function')
    stores.add({ stopCorpusEvents: () => { stops += 1 }, startCorpusEvents: () => { starts += 1 } })
    callbacks[0]?.dispose?.()
    callbacks[0]?.accept?.()
    module()
    expect(callbacks[1]?.dispose).toBeTypeOf('function')
    callbacks[1]?.dispose?.()
    expect(stops).toBe(2)
    expect(starts).toBe(1)
  })
  it('releases corpus listeners on store disposal before a new store registers', async () => {
    tauri.isTauri.mockReturnValue(true)
    const handlers: Array<{ event: string; callback: (event: { payload: ScheduledCorpusSnapshot }) => void; active: boolean }> = []
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: ScheduledCorpusSnapshot }) => void) => {
      const handler = { event, callback, active: true }
      handlers.push(handler)
      return Promise.resolve(() => { handler.active = false })
    })
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    store.startCorpusEvents()
    await Promise.resolve()
    expect(tauri.listen).toHaveBeenCalledTimes(2)
    const disposedHandlers = [...handlers]
    expect(disposedHandlers).toHaveLength(2)
    store.$dispose()
    await Promise.resolve()
    expect(disposedHandlers.every(handler => !handler.active)).toBe(true)
    const next = useDependencyInsightsStore()
    next.startCorpusEvents()
    await Promise.resolve()
    expect(tauri.listen).toHaveBeenCalledTimes(4)
    const activeHandlers = handlers.filter(handler => handler.active)
    expect(activeHandlers).toHaveLength(2)
    expect(disposedHandlers.every(handler => !handler.active)).toBe(true)
    const data = advisoryCorpusStatus()
    const scheduled = validatedSnapshot(scheduledCorpusSnapshot(data))
    for (const handler of activeHandlers) if (handler.event === ADVISORY_CORPUS_STATUS_EVENT) handler.callback({ payload: scheduled })
    await Promise.resolve()
    expect(api.getAdvisoryCorpusStatus).not.toHaveBeenCalled()
    expect(next.corpus.data).toEqual(data)
    next.$dispose()
  })
  it('Drops a pending corpus response after the store is disposed', async () => {
    tauri.isTauri.mockReturnValue(true)
    tauri.listen.mockResolvedValue(vi.fn())
    const pending = deferred<AdvisoryCorpusStatus>()
    vi.mocked(api.getAdvisoryCorpusStatus).mockReturnValue(pending.promise)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    const loading = store.loadCorpus()
    store.$dispose()
    pending.resolve({ provenance: dependencyInsight().provenance, recordCount: 1,
      occupiedBytes: 1, budgetBytes: 1024, countsByEcosystem: [{ ecosystem: 'npm', count: 1 }] })
    await loading
    expect(store.corpus.data).toBeNull()
  })
  it('retries corpus listener registration after listen rejects', async () => {
    tauri.isTauri.mockReturnValue(true)
    tauri.listen.mockRejectedValueOnce(new Error('listener unavailable')).mockResolvedValue(vi.fn())
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await Promise.resolve()
    await Promise.resolve()
    expect(store.corpus.status).toBe('failed')
    store.startCorpusEvents()
    await Promise.resolve()
    expect(tauri.listen).toHaveBeenCalledTimes(3)
    store.$dispose()
  })
  it('pulls a scheduled failure emitted before listeners registered', async () => {
    tauri.isTauri.mockReturnValue(true)
    tauri.listen.mockResolvedValue(vi.fn())
    const scheduled = validatedSnapshot(scheduledCorpusSnapshot(null))
    vi.mocked(api.getScheduledAdvisoryCorpusStatus).mockResolvedValue(scheduled)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await Promise.resolve()
    await Promise.resolve()
    await Promise.resolve()
    expect(api.getScheduledAdvisoryCorpusStatus).toHaveBeenCalledOnce()
    expect(store.schedulerFailed).toBe(true)
    expect(store.corpus.status).toBe('failed')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useToastStore().items).toHaveLength(1)
    store.$dispose()
  })
  it('ignores a restored saturation snapshot while the background scheduler retries', () => {
    const store = useDependencyInsightsStore()
    const snapshot = validatedSnapshot(scheduledCorpusSnapshot(null, FIRST_SCHEDULER_GENERATION, 'scheduler saturated'))
    snapshot.error = { code: 'scheduler_saturated', message: 'scheduler saturated: 32 queued jobs at capacity 32', refusal: null }
    store.applyScheduledCorpus(snapshot)
    store.applyScheduledCorpus(snapshot)
    expect(store.schedulerFailed).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })
  it('settles an explicit status request after a scheduled failure and rejects stale events', async () => {
    tauri.isTauri.mockReturnValue(true)
    let statusEvent: ((event: { payload: ScheduledCorpusSnapshot }) => void) | undefined
    let errorEvent: ((event: { payload: ScheduledCorpusSnapshot }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: ScheduledCorpusSnapshot }) => void) => {
      if (event === ADVISORY_CORPUS_STATUS_EVENT) statusEvent = callback
      if (event === ADVISORY_CORPUS_ERROR_EVENT) errorEvent = callback
      return Promise.resolve(vi.fn())
    })
    const recovered = advisoryCorpusStatus(3)
    vi.mocked(api.getAdvisoryCorpusStatus).mockResolvedValue(recovered)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await Promise.resolve()
    if (errorEvent === undefined || statusEvent === undefined) throw new Error('Corpus listeners required')
    errorEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(null, FIRST_SCHEDULER_GENERATION, 'scheduled sync failed')) })
    expect(store.corpus.status).toBe('failed')
    await store.loadCorpus()
    expect(store.corpus.status).toBe('unknown')
    expect(store.corpus.data).toEqual(recovered)
    expect(store.schedulerFailed).toBe(false)
    vi.mocked(api.syncAdvisoryCorpus).mockResolvedValue(corpusSyncOutcome(recovered))
    await store.loadCorpus({ ecosystems: ['npm'], budgetBytes: recovered.budgetBytes, force: false })
    expect(api.syncAdvisoryCorpus).toHaveBeenCalledOnce()
    statusEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(advisoryCorpusStatus(2), FIRST_SCHEDULER_GENERATION)) })
    expect(store.corpus.data).toEqual(recovered)
    store.$dispose()
  })
  it('drops a pre sync status response when a newer scheduled snapshot arrives', async () => {
    tauri.isTauri.mockReturnValue(true)
    let statusEvent: ((event: { payload: ScheduledCorpusSnapshot }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: ScheduledCorpusSnapshot }) => void) => {
      if (event === ADVISORY_CORPUS_STATUS_EVENT) statusEvent = callback
      return Promise.resolve(vi.fn())
    })
    const old = deferred<AdvisoryCorpusStatus>()
    const previous = advisoryCorpusStatus()
    const fetchedAtMillis = previous.provenance.fetchedAtMillis
    if (fetchedAtMillis === null) throw new Error('Timestamp required')
    const current = { ...advisoryCorpusStatus(2), provenance: { ...previous.provenance, fetchedAtMillis: fetchedAtMillis + STATUS_TIMESTAMP_STEP_MILLIS } }
    vi.mocked(api.getAdvisoryCorpusStatus).mockReturnValueOnce(old.promise)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    const pending = store.loadCorpus()
    if (statusEvent === undefined) throw new Error('Corpus listener required')
    statusEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(current)) })
    await Promise.resolve()
    old.resolve(previous)
    await pending
    await Promise.resolve()
    expect(api.getAdvisoryCorpusStatus).toHaveBeenCalledTimes(1)
    expect(store.corpus.data).toEqual(current)
    store.$dispose()
  })
  it('counts an explicit sync response once', async () => {
    const data = advisoryCorpusStatus()
    vi.mocked(api.syncAdvisoryCorpus).mockResolvedValue(corpusSyncOutcome(data))
    const store = useDependencyInsightsStore()
    const initial = store.corpusSyncGeneration
    await store.loadCorpus({ ecosystems: ['npm'], budgetBytes: data.budgetBytes, force: false })
    expect(store.corpusSyncGeneration).toBe(initial + DEPENDENCY_GENERATION_STEP)
    expect(api.getAdvisoryCorpusStatus).not.toHaveBeenCalled()
  })
  it('Shares a pending explicit corpus sync between repeated clicks', async () => {
    const response = deferred<AdvisoryCorpusSyncOutcome>()
    vi.mocked(api.syncAdvisoryCorpus).mockReturnValue(response.promise)
    const store = useDependencyInsightsStore()
    const request = { ecosystems: ['npm' as const], budgetBytes: 1024, force: false }
    const first = store.loadCorpus(request)
    const second = store.loadCorpus(request)
    expect(store.corpusSyncInFlight).toBe(true)
    expect(api.syncAdvisoryCorpus).toHaveBeenCalledTimes(1)
    response.resolve(corpusSyncOutcome({ provenance: dependencyInsight().provenance, recordCount: 1,
      occupiedBytes: 1, budgetBytes: request.budgetBytes, countsByEcosystem: [{ ecosystem: 'npm', count: 1 }] }))
    await Promise.all([first, second])
    expect(store.corpusSyncGeneration).toBe(DEPENDENCY_GENERATION_STEP)
  })
  it('keeps an explicit sync outcome when a status read started during the sync finishes first', async () => {
    const sync = deferred<AdvisoryCorpusSyncOutcome>()
    const read = deferred<AdvisoryCorpusStatus>()
    const stale = advisoryCorpusStatus()
    const installed = advisoryCorpusStatus(2)
    vi.mocked(api.syncAdvisoryCorpus).mockReturnValue(sync.promise)
    vi.mocked(api.getAdvisoryCorpusStatus).mockReturnValue(read.promise)
    const store = useDependencyInsightsStore()
    const pendingSync = store.loadCorpus({ ecosystems: ['npm'], budgetBytes: installed.budgetBytes, force: false })
    const pendingRead = store.loadCorpus()
    expect(api.getAdvisoryCorpusStatus).toHaveBeenCalledTimes(1)
    read.resolve(stale)
    await pendingRead
    sync.resolve(corpusSyncOutcome(installed))
    await pendingSync
    expect(store.corpus.data).toEqual(installed)
    expect(store.corpusEcosystems).toEqual(corpusSyncOutcome(installed).ecosystems)
    expect(store.corpusSyncGeneration).toBe(DEPENDENCY_GENERATION_STEP)
  })
  it('Counts a background sync and drops the older explicit response', async () => {
    tauri.isTauri.mockReturnValue(true)
    let statusEvent: ((event: { payload: ScheduledCorpusSnapshot }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: ScheduledCorpusSnapshot }) => void) => {
      if (event === ADVISORY_CORPUS_STATUS_EVENT) statusEvent = callback
      return Promise.resolve(vi.fn())
    })
    const response = deferred<AdvisoryCorpusSyncOutcome>()
    const base = advisoryCorpusStatus()
    const fetchedAtMillis = base.provenance.fetchedAtMillis
    if (fetchedAtMillis === null) throw new Error('Timestamp required')
    const background = { ...base, provenance: { ...base.provenance, fetchedAtMillis: fetchedAtMillis + STATUS_TIMESTAMP_STEP_MILLIS } }
    const explicit = { ...base, provenance: { ...base.provenance, fetchedAtMillis: fetchedAtMillis + 2 * STATUS_TIMESTAMP_STEP_MILLIS } }
    vi.mocked(api.syncAdvisoryCorpus).mockReturnValue(response.promise)
    vi.mocked(api.getAdvisoryCorpusStatus).mockResolvedValue(background)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await Promise.resolve()
    const initial = store.corpusSyncGeneration
    const pending = store.loadCorpus({ ecosystems: ['npm'], budgetBytes: base.budgetBytes, force: false })
    if (statusEvent === undefined) throw new Error('Corpus listener required')
    statusEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(background)) })
    response.resolve(corpusSyncOutcome(explicit))
    await pending
    expect(store.corpusSyncGeneration).toBe(initial + DEPENDENCY_GENERATION_STEP)
    store.$dispose()
  })
  it('drops an explicit sync response after a newer background status refresh', async () => {
    tauri.isTauri.mockReturnValue(true)
    let statusEvent: ((event: { payload: ScheduledCorpusSnapshot }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: ScheduledCorpusSnapshot }) => void) => {
      if (event === ADVISORY_CORPUS_STATUS_EVENT) statusEvent = callback
      return Promise.resolve(vi.fn())
    })
    const response = deferred<AdvisoryCorpusSyncOutcome>()
    const stale = advisoryCorpusStatus()
    const current = advisoryCorpusStatus(2)
    vi.mocked(api.syncAdvisoryCorpus).mockReturnValue(response.promise)
    vi.mocked(api.getAdvisoryCorpusStatus).mockResolvedValue(current)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await Promise.resolve()
    const pending = store.loadCorpus({ ecosystems: ['npm'], budgetBytes: stale.budgetBytes, force: false })
    if (statusEvent === undefined) throw new Error('Corpus listener required')
    statusEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(current)) })
    await store.loadCorpus()
    expect(store.corpus.data).toEqual(current)
    response.resolve(corpusSyncOutcome(stale))
    await pending
    expect(store.corpus.data).toEqual(current)
    store.$dispose()
  })
  it('counts a revalidation even when aggregate status identity is unchanged', async () => {
    tauri.isTauri.mockReturnValue(true)
    let statusEvent: ((event: { payload: ScheduledCorpusSnapshot }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: ScheduledCorpusSnapshot }) => void) => {
      if (event === ADVISORY_CORPUS_STATUS_EVENT) statusEvent = callback
      return Promise.resolve(vi.fn())
    })
    const status = advisoryCorpusStatus()
    vi.mocked(api.getAdvisoryCorpusStatus).mockResolvedValue(status)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await store.loadCorpus()
    if (statusEvent === undefined) throw new Error('Corpus listener required')
    statusEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(status)) })
    await Promise.resolve()
    expect(api.getAdvisoryCorpusStatus).toHaveBeenCalledTimes(1)
    expect(store.corpusSyncGeneration).toBe(DEPENDENCY_GENERATION_STEP)
    store.$dispose()
  })
  it('newer scheduled snapshots supersede older reads and event generations', async () => {
    tauri.isTauri.mockReturnValue(true)
    let statusEvent: ((event: { payload: ScheduledCorpusSnapshot }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: ScheduledCorpusSnapshot }) => void) => {
      if (event === ADVISORY_CORPUS_STATUS_EVENT) statusEvent = callback
      return Promise.resolve(vi.fn())
    })
    const read = deferred<AdvisoryCorpusStatus>()
    vi.mocked(api.getAdvisoryCorpusStatus).mockReturnValueOnce(read.promise)
    const status = advisoryCorpusStatus()
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    const initial = store.loadCorpus()
    if (statusEvent === undefined) throw new Error('Corpus listener required')
    statusEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(status)) })
    statusEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(advisoryCorpusStatus(3), NEXT_SCHEDULER_GENERATION)) })
    statusEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(advisoryCorpusStatus(2))) })
    expect(api.getAdvisoryCorpusStatus).toHaveBeenCalledTimes(1)
    read.resolve(status)
    await initial
    await Promise.resolve()
    expect(store.corpus.data?.recordCount).toBe(3)
    expect(store.corpusSyncGeneration).toBe(2 * DEPENDENCY_GENERATION_STEP)
    store.$dispose()
  })
  it('counts explicit and background sync failures once each', async () => {
    tauri.isTauri.mockReturnValue(true)
    let errorEvent: ((event: { payload: unknown }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: unknown }) => void) => {
      if (event === ADVISORY_CORPUS_ERROR_EVENT) errorEvent = callback
      return Promise.resolve(vi.fn())
    })
    vi.mocked(api.syncAdvisoryCorpus).mockRejectedValue(new Error('explicit sync failed'))
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await store.loadCorpus({ ecosystems: ['npm'], budgetBytes: 1024, force: false })
    expect(store.corpusSyncGeneration).toBe(DEPENDENCY_GENERATION_STEP)
    if (errorEvent === undefined) throw new Error('Corpus error listener required')
    errorEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(null, undefined, 'background sync failed')) })
    expect(store.corpusSyncGeneration).toBe(2 * DEPENDENCY_GENERATION_STEP)
    store.$dispose()
  })
  it('Drops an older explicit failure after a background error', async () => {
    tauri.isTauri.mockReturnValue(true)
    let errorEvent: ((event: { payload: unknown }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: unknown }) => void) => {
      if (event === ADVISORY_CORPUS_ERROR_EVENT) errorEvent = callback
      return Promise.resolve(vi.fn())
    })
    const response = deferred<AdvisoryCorpusSyncOutcome>()
    vi.mocked(api.syncAdvisoryCorpus).mockReturnValue(response.promise)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await Promise.resolve()
    const pending = store.loadCorpus({ ecosystems: ['npm'], budgetBytes: 1024, force: false })
    if (errorEvent === undefined) throw new Error('Corpus error listener required')
    errorEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(null, undefined, 'background sync failed')) })
    response.reject(new Error('explicit sync failed'))
    await pending
    expect(store.corpusSyncGeneration).toBe(DEPENDENCY_GENERATION_STEP)
    expect(store.corpus.message).toContain('background sync failed')
    store.$dispose()
  })
  it('Drops an older explicit success after a background failure', async () => {
    tauri.isTauri.mockReturnValue(true)
    let errorEvent: ((event: { payload: unknown }) => void) | undefined
    tauri.listen.mockImplementation((event: string, callback: (event: { payload: unknown }) => void) => {
      if (event === ADVISORY_CORPUS_ERROR_EVENT) errorEvent = callback
      return Promise.resolve(vi.fn())
    })
    const response = deferred<AdvisoryCorpusSyncOutcome>()
    const data = advisoryCorpusStatus()
    vi.mocked(api.syncAdvisoryCorpus).mockReturnValue(response.promise)
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await Promise.resolve()
    const pending = store.loadCorpus({ ecosystems: ['npm'], budgetBytes: data.budgetBytes, force: false })
    if (errorEvent === undefined) throw new Error('Corpus error listener required')
    errorEvent({ payload: validatedSnapshot(scheduledCorpusSnapshot(null, undefined, 'background sync failed')) })
    expect(store.corpus.status).toBe('failed')
    expect(store.corpusSyncGeneration).toBe(DEPENDENCY_GENERATION_STEP)
    response.resolve(corpusSyncOutcome(data))
    await pending
    expect(store.corpus.data).toBeNull()
    expect(store.corpus.message).toContain('background sync failed')
    expect(store.corpusSyncGeneration).toBe(DEPENDENCY_GENERATION_STEP)
    store.$dispose()
  })
  it('Keeps newer refreshed status after an older explicit failure', async () => {
    const explicit = deferred<AdvisoryCorpusSyncOutcome>()
    const data = { provenance: dependencyInsight().provenance, recordCount: 1, occupiedBytes: 1,
      budgetBytes: 1024, countsByEcosystem: [{ ecosystem: 'npm' as const, count: 1 }] }
    vi.mocked(api.syncAdvisoryCorpus).mockReturnValue(explicit.promise)
    vi.mocked(api.getAdvisoryCorpusStatus).mockResolvedValue(data)
    const store = useDependencyInsightsStore()
    const pending = store.loadCorpus({ ecosystems: ['npm'], budgetBytes: data.budgetBytes, force: false })
    await store.refreshCorpus(true)
    explicit.reject(new Error('older sync failed'))
    await pending
    expect(store.corpus.data).toEqual(data)
    expect(store.corpus.message).toBeNull()
    expect(store.corpusSyncGeneration).toBe(0)
  })
  it('Preserves typed refusals from background error events', async () => {
    const store = useDependencyInsightsStore()
    const refusal = { code: 'dependency_insights_rejected' as const, message: 'budget exceeded',
      refusal: { kind: 'dependencyInsights' as const, reason: 'bundleOverBudget' as const } }
    store.publishCorpusSyncFailure(refusal)
    expect(store.corpus.refusal).toBe('bundleOverBudget')
    expect(store.corpus.message).toBe(refusal.message)
    expect(useMessagesStore().items.filter(item => item.text === refusal.message)).toHaveLength(1)
    store.publishCorpusSyncFailure({ ...refusal, refusal: { kind: 'dependencyInsights' as const, reason: 'corpusStaleBeyondHorizon' as const } })
    expect(store.corpus.refusal).toBe('corpusStaleBeyondHorizon')
    expect(store.corpus.status).toBe('stale')
  })
  it('superseded request generation never writes a later selection', async () => {
    const first = deferred<DependencyInsight>()
    vi.mocked(api.getDependencyInsight).mockReturnValueOnce(first.promise).mockResolvedValueOnce(dependencyInsight('later'))
    const store = useDependencyInsightsStore()
    const earlier = store.select(dependencySelection('earlier'))
    await store.select(dependencySelection('later'))
    first.resolve(dependencyInsight('earlier'))
    await earlier
    expect(store.selection?.identity.name).toBe('later')
    expect(store.detail.data?.identity.name).toBe('later')
  })
  it('drops a superseded rejection and a comparison after selection changes', async () => {
    const first = deferred<DependencyInsight>()
    const comparison = deferred<DependencyComparison>()
    vi.mocked(api.getDependencyInsight).mockReturnValueOnce(first.promise).mockResolvedValue(dependencyInsight('later'))
    vi.mocked(api.compareDependencies).mockReturnValue(comparison.promise)
    const store = useDependencyInsightsStore()
    const earlier = store.select(dependencySelection('earlier'))
    const comparing = store.compare()
    await store.select(dependencySelection('later'))
    first.reject(new Error('earlier failed'))
    comparison.resolve(dependencyComparison())
    await Promise.all([earlier, comparing])
    expect(store.detail.data?.identity.name).toBe('later')
    expect(store.detail.message).toBeNull()
    expect(store.comparison.data).toBeNull()
    expect(store.comparison.status).toBe('absent')
  })
  it('typed refusals surface as modelled states never as success', async () => {
    const cases = {
      bundleOverBudget: 'failed', bundleOriginRejected: 'failed', bundleDigestMismatch: 'failed',
      archiveEntryPathRejected: 'failed', archiveEntryOverCap: 'failed', advisoryRecordInvalid: 'invalid',
      manifestParseFailed: 'failed', lockfileParseFailed: 'failed', workspaceRootNotResolvable: 'failed',
      onlineScanDisabled: 'offline', corpusAbsent: 'absent', corpusStaleBeyondHorizon: 'stale',
      tokenRequiredButAbsent: 'failed', requestSuperseded: 'failed', advisorySourceUnconfigured: 'absent',
      ecosystemDisabled: 'unsupported', enabledEcosystemsNotCanonical: 'failed', corpusBudgetOutOfRange: 'failed',
      syncCadenceOutOfRange: 'failed', unsupportedSchemaVersion: 'failed', privateSourceNotTransmittable: 'unsupported',
      dependencyNameTooLong: 'failed', releasePackageNameInvalid: 'failed', releaseOriginRejected: 'failed',
      releaseResponseOverCap: 'failed', releasePayloadInvalid: 'invalid', releaseRequestFailed: 'failed',
      releaseHttpStatusRejected: 'failed', releaseRateLimited: 'failed', corpusSyncFailed: 'failed',
    } satisfies Record<IpcDependencyInsightsRefusal, string>
    async function check(reason: IpcDependencyInsightsRefusal, status: string): Promise<void> {
      vi.mocked(api.getDependencyInsight).mockRejectedValue(new api.DependencyInsightsApiError({ code: 'dependency_insights_rejected', message: reason, refusal: { kind: 'dependencyInsights', reason } }))
      const store = useDependencyInsightsStore()
      await store.select(dependencySelection())
      expect(store.detail.status).toBe(status)
      expect(store.detail.refusal).toBe(reason)
      expect(store.detail.data).toBeNull()
    }
    function isRefusal(reason: string): reason is IpcDependencyInsightsRefusal {
      return Object.hasOwn(cases, reason)
    }
    for (const [reason, status] of Object.entries(cases)) {
      if (!isRefusal(reason)) throw new Error('Missing refusal fixture')
      await check(reason, status)
    }
    expect(vi.mocked(api.getDependencyInsight).mock.calls.length).toBeGreaterThanOrEqual(29)
  })
  it('rejects a response for another manifest of the same package', async () => {
    const data = dependencyInsight()
    data.identity.manifestPath = 'other/package.json'
    vi.mocked(api.getDependencyInsight).mockResolvedValue(data)
    const store = useDependencyInsightsStore()
    await store.select(dependencySelection())
    expect(store.detail.status).toBe('invalid')
    expect(store.detail.data).toBeNull()
  })
  it('snapshots selection identity and scope before awaiting', async () => {
    const pending = deferred<DependencyInsight>()
    vi.mocked(api.getDependencyInsight).mockReturnValue(pending.promise)
    const selected = dependencySelection()
    const store = useDependencyInsightsStore()
    const request = store.select(selected)
    selected.identity.name = 'mutated'
    selected.scope = { ...selected.scope, headRevision: 'changed' }
    pending.resolve(dependencyInsight())
    await request
    expect(store.selection?.identity.name).toBe('example')
    expect(store.selection?.scope.headRevision).toBe('head')
  })
  it('clearing selection cancels pending detail writes', async () => {
    const pending = deferred<DependencyInsight>()
    vi.mocked(api.getDependencyInsight).mockReturnValue(pending.promise)
    const store = useDependencyInsightsStore()
    const request = store.select(dependencySelection())
    store.clearSelection()
    pending.resolve(dependencyInsight())
    await request
    expect(store.detail.data).toBeNull()
    expect(store.selection).toBeNull()
  })
  it('drops reports after a selection change and never scans on selection', async () => {
    const pending = deferred<DependencyInsightReport>()
    vi.mocked(api.getDependencyInsight).mockResolvedValueOnce(dependencyInsight()).mockResolvedValueOnce(dependencyInsight('later'))
    vi.mocked(api.analyzeDependencies).mockReturnValue(pending.promise)
    const store = useDependencyInsightsStore()
    await store.select(dependencySelection())
    expect(api.scanDependenciesOnline).not.toHaveBeenCalled()
    expect(api.analyzeDependencies).not.toHaveBeenCalled()
    const analyzing = store.analyze()
    await store.select(dependencySelection('later'))
    pending.resolve({ schemaVersion: 2, scope: dependencySelection().scope, insights: [dependencyInsight()], provenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }], truncated: false })
    await analyzing
    expect(store.report.data).toBeNull()
    expect(store.report.status).toBe('absent')
  })
  it('superseded corpus status cannot overwrite a later sync refusal', async () => {
    const pending = deferred<AdvisoryCorpusStatus>()
    vi.mocked(api.getAdvisoryCorpusStatus).mockReturnValue(pending.promise)
    vi.mocked(api.syncAdvisoryCorpus).mockRejectedValue(new api.DependencyInsightsApiError({ code: 'dependency_insights_rejected', message: 'invalid', refusal: { kind: 'dependencyInsights', reason: 'advisoryRecordInvalid' } }))
    const store = useDependencyInsightsStore()
    const loading = store.loadCorpus()
    await store.loadCorpus({ ecosystems: ['npm'], budgetBytes: 1024, force: false })
    pending.resolve({ provenance: dependencyInsight().provenance, recordCount: 1, occupiedBytes: 1, budgetBytes: 1024, countsByEcosystem: [{ ecosystem: 'npm', count: 1 }] })
    await loading
    expect(store.corpus.status).toBe('invalid')
    expect(store.corpus.data).toBeNull()
  })
  it('invalid corpus and sync responses remain invalid', async () => {
    const error = new api.DependencyInsightsApiError({ code: 'dependency_insights_rejected', message: 'unavailable', refusal: { kind: 'dependencyInsights', reason: 'advisoryRecordInvalid' } })
    vi.mocked(api.getAdvisoryCorpusStatus).mockRejectedValue(error)
    vi.mocked(api.syncAdvisoryCorpus).mockRejectedValue(error)
    const store = useDependencyInsightsStore()
    await store.loadCorpus()
    expect(store.corpus.status).toBe('invalid')
    await store.loadCorpus({ ecosystems: ['npm'], budgetBytes: 1024, force: false })
    expect(store.corpus.status).toBe('invalid')
    expect(store.corpus.data).toBeNull()
  })
})

it('keeps fresh synced corpus metadata separate from a clear dependency verdict', async () => {
  const data: AdvisoryCorpusStatus = { provenance: dependencyInsight().provenance, recordCount: 3, occupiedBytes: 4096, budgetBytes: 1048576,
    countsByEcosystem: [{ ecosystem: 'npm', count: 1 }, { ecosystem: 'cratesIo', count: 2 }] }
  vi.mocked(api.syncAdvisoryCorpus).mockResolvedValue(corpusSyncOutcome(data))
  const store = useDependencyInsightsStore()
  await store.loadCorpus({ ecosystems: ['npm', 'cratesIo'], budgetBytes: data.budgetBytes, force: false })
  expect(store.corpus.data?.countsByEcosystem.length).toBeGreaterThanOrEqual(2)
  expect(store.corpus.data).toEqual(data)
  expect(store.corpus.status).toBe('unknown')
  expect(store.detail.data).toBeNull()
  expect(api.getDependencyInsight).not.toHaveBeenCalled()
})

it('keeps imported corpus status and per ecosystem failures after partial sync', async () => {
  const outcome = partialCorpusSyncOutcome()
  vi.mocked(api.syncAdvisoryCorpus).mockResolvedValue(outcome)
  const store = useDependencyInsightsStore()
  await store.loadCorpus({ ecosystems: ['npm', 'cratesIo'], budgetBytes: outcome.status.budgetBytes, force: false })
  expect(store.corpus.data).toEqual(outcome.status)
  expect(store.corpus.status).toBe('unknown')
  expect(store.corpusEcosystems).toEqual(outcome.ecosystems)
  expect(store.corpusSyncFailures).toEqual(outcome.failures)
  expect(store.corpusSyncOutcome).toEqual({ kind: 'succeeded' })
  store.receiveScheduledCorpus({ generation: FIRST_SCHEDULER_GENERATION, outcome, error: null })
  expect(store.corpus.data).toEqual(outcome.status)
  expect(store.corpusSyncFailures).toEqual(outcome.failures)
})

it('clears partial sync evidence after an independent status read changes the corpus', async () => {
  const partial = partialCorpusSyncOutcome()
  const fresh = advisoryCorpusStatus(3)
  vi.mocked(api.syncAdvisoryCorpus).mockResolvedValue(partial)
  vi.mocked(api.getAdvisoryCorpusStatus).mockResolvedValue(fresh)
  const store = useDependencyInsightsStore()
  await store.loadCorpus({ ecosystems: ['npm', 'cratesIo'], budgetBytes: partial.status.budgetBytes, force: false })
  expect(store.corpusSyncFailures).toHaveLength(1)
  expect(store.corpusEcosystems).toHaveLength(2)
  await store.loadCorpus()
  expect(store.corpus.data).toEqual(fresh)
  expect(store.corpusSyncFailures).toEqual([])
  expect(store.corpusEcosystems).toEqual([])
  expect(store.corpusSyncOutcome).toEqual({ kind: 'succeeded' })
})

it('forwards exact selectors and advances a stable detail selection generation', async () => {
  vi.mocked(api.getDependencyInsight).mockResolvedValue(dependencyInsight())
  const store = useDependencyInsightsStore()
  await store.select(dependencySelection())
  const first = vi.mocked(api.getDependencyInsight).mock.calls[0]
  expect(first).toBeDefined()
  expect(first?.[2]).toEqual({ identity: dependencyInsight().identity, version: '1.0.0' })
  await store.select(dependencySelection())
  const second = vi.mocked(api.getDependencyInsight).mock.calls[1]
  expect(second).toBeDefined()
  expect(second?.[1].selectionId).toBe(first?.[1].selectionId)
  expect(second?.[1].generation).toBeGreaterThan(first?.[1].generation ?? Number.MAX_SAFE_INTEGER)
  const wrong = dependencyInsight()
  if (wrong.resolved === null) throw new Error('Resolved fixture required')
  wrong.resolved.version = '2.0.0'
  await store.select(dependencySelection(), wrong)
  expect(store.detail.status).toBe('invalid')
  expect(store.detail.data).toBeNull()
})

it('retains report bundles and explicit non-green aggregate freshness', async () => {
  const store = useDependencyInsightsStore()
  const requested = dependencySelection()
  requested.scope = { ...requested.scope, ecosystems: ['npm', 'cratesIo'] }
  await store.select(requested, dependencyInsight())
  const selection = store.selection
  if (selection === null) throw new Error('Selection required')
  const cargo = dependencyInsight('cargo-example')
  cargo.identity.ecosystem = 'cratesIo'
  cargo.provenance.bundleRevisionSha256 = 'b'.repeat(64)
  cargo.provenance.freshness = 'stale'
  cargo.status = 'stale'
  const rows = [dependencyInsight(), cargo]
  const data: DependencyInsightReport = { schemaVersion: 2, scope: selection.scope, insights: rows,
    provenance: rows.map(row => ({ ecosystem: row.identity.ecosystem, provenance: row.provenance })), truncated: false }
  vi.mocked(api.analyzeDependencies).mockResolvedValue(data)
  await store.analyze()
  expect(store.report.data?.provenance.length).toBeGreaterThanOrEqual(2)
  expect(store.report.data).toEqual(data)
  expect(store.report.status).toBe('stale')
  expect(store.detail.status).toBe('clear')
  vi.mocked(api.analyzeDependencies).mockResolvedValue({ ...data, insights: [], provenance: [] })
  await store.analyze()
  expect(store.report.status).toBe('absent')
})

it('retains comparison evidence without the obsolete missing-provenance warning', async () => {
  const store = useDependencyInsightsStore()
  await store.select(dependencySelection(), dependencyInsight())
  const data = dependencyComparison()
  vi.mocked(api.compareDependencies).mockResolvedValue(data)
  await store.compare()
  expect(store.comparison.data?.baseProvenance.length).toBeGreaterThanOrEqual(1)
  expect(store.comparison.data?.headProvenance.length).toBeGreaterThanOrEqual(1)
  expect(store.comparison.status).toBe('unknown')
  expect(store.comparison.message).not.toContain('no per-side advisory provenance')
  for (const bundle of data.headProvenance) bundle.provenance.freshness = 'invalid'
  await store.compare()
  expect(store.comparison.status).toBe('invalid')
  expect(store.comparison.data).toEqual(data)
})


it('refreshes only the exact selected row from online results and preserves its bundle', async () => {
  const store = useDependencyInsightsStore()
  await store.select(dependencySelection(), dependencyInsight())
  const selected = store.selection
  if (selected === null) throw new Error('Selection required')
  const wrong = dependencyInsight()
  wrong.identity.manifestPath = 'other/package.json'
  const refreshed = dependencyInsight()
  refreshed.releases = { state: 'known', latestWithinConstraint: '1.9.0', latestStableOverall: '2.0.0', majorUpgrade: true }
  refreshed.provenance.bundleRevisionSha256 = 'b'.repeat(64)
  const rows = [wrong, refreshed]
  vi.mocked(api.scanDependenciesOnline).mockResolvedValue({ schemaVersion: 2, scope: selected.scope, insights: rows,
    provenance: rows.map(row => ({ ecosystem: row.identity.ecosystem, provenance: row.provenance })), truncated: false })
  const scanning = store.analyze(true)
  expect(store.detail.status).toBe('loading')
  expect(store.detail.data).toBeNull()
  await scanning
  expect(store.report.data?.insights.length).toBeGreaterThanOrEqual(2)
  expect(store.detail.data).toEqual(refreshed)
  expect(store.detail.status).toBe('clear')
  expect(api.getDependencyInsight).not.toHaveBeenCalled()
})

it('refresh refusals missing duplicate and truncated selections cannot retain an earlier clear verdict', async () => {
  const store = useDependencyInsightsStore()
  await store.select(dependencySelection(), dependencyInsight())
  const selected = store.selection
  if (selected === null) throw new Error('Selection required')
  for (const rows of [[], [dependencyInsight(), dependencyInsight()]]) {
    vi.mocked(api.analyzeDependencies).mockResolvedValue({ schemaVersion: 2, scope: selected.scope, insights: rows,
      provenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }], truncated: false })
    await store.analyze()
    expect(store.detail.status).toBe('invalid')
    expect(store.detail.data).toBeNull()
  }
  expect(vi.mocked(api.analyzeDependencies).mock.calls.length).toBeGreaterThanOrEqual(2)
  vi.mocked(api.analyzeDependencies).mockResolvedValue({ schemaVersion: 2, scope: selected.scope, insights: [dependencyInsight()],
    provenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }], truncated: true })
  await store.analyze()
  expect(store.detail.status).toBe('unknown')
  expect(store.detail.data?.status).toBe('unknown')
  vi.mocked(api.analyzeDependencies).mockRejectedValue(new Error('Refresh failed'))
  await store.analyze()
  expect(store.detail.status).toBe('failed')
  expect(store.detail.data).toBeNull()
})

it('an earlier refresh cannot overwrite a later selection or refresh refusal', async () => {
  const store = useDependencyInsightsStore()
  await store.select(dependencySelection(), dependencyInsight())
  const scope = store.selection?.scope
  if (scope === undefined) throw new Error('Selection required')
  const pending = deferred<DependencyInsightReport>()
  vi.mocked(api.scanDependenciesOnline).mockReturnValueOnce(pending.promise)
  const scanning = store.analyze(true)
  vi.mocked(api.analyzeDependencies).mockRejectedValue(new Error('Later refresh failed'))
  await store.analyze()
  pending.resolve({ schemaVersion: 2, scope, insights: [dependencyInsight()],
    provenance: [{ ecosystem: 'npm', provenance: dependencyInsight().provenance }], truncated: false })
  await scanning
  expect(store.detail.status).toBe('failed')
  expect(store.detail.data).toBeNull()
  const later = deferred<DependencyInsightReport>()
  vi.mocked(api.scanDependenciesOnline).mockReturnValueOnce(later.promise)
  const refreshing = store.analyze(true)
  await store.select(dependencySelection('later'), dependencyInsight('later'))
  later.reject(new Error('Old selection failed'))
  await refreshing
  expect(store.detail.data?.identity.name).toBe('later')
  expect(store.detail.status).toBe('clear')
})


it('a pending exact lookup cannot overwrite refreshed selected evidence', async () => {
  const pending = deferred<DependencyInsight>()
  vi.mocked(api.getDependencyInsight).mockReturnValueOnce(pending.promise)
  const store = useDependencyInsightsStore()
  const selecting = store.select(dependencySelection())
  const scope = store.selection?.scope
  if (scope === undefined) throw new Error('Selection required')
  const row = dependencyInsight()
  row.status = 'stale'
  row.provenance.freshness = 'stale'
  vi.mocked(api.analyzeDependencies).mockResolvedValue({ schemaVersion: 2, scope, insights: [row],
    provenance: [{ ecosystem: 'npm', provenance: row.provenance }], truncated: false })
  await store.analyze()
  pending.resolve(dependencyInsight())
  await selecting
  expect(store.detail.data).toEqual(row)
  expect(store.detail.status).toBe('stale')
})

it('preserves a PR review identity without a local path for details comparison and scans', async () => {
  const selection = dependencySelection()
  const review = { connectionId: 'account', remoteId: 'remote', fullPath: 'owner/repo', number: 2 }
  selection.target = { repoPath: null, review: { ...review } }
  const row = dependencyInsight()
  vi.mocked(api.getDependencyInsight).mockResolvedValue(row)
  vi.mocked(api.compareDependencies).mockResolvedValue(dependencyComparison())
  const store = useDependencyInsightsStore()
  await store.select(selection)
  if (selection.target.review === null || store.selection === null) throw new Error('Review selection required')
  selection.target.review.number += 1
  const data: DependencyInsightReport = { schemaVersion: 2, scope: store.selection.scope, insights: [row],
    provenance: [{ ecosystem: row.identity.ecosystem, provenance: row.provenance }], truncated: false }
  vi.mocked(api.analyzeDependencies).mockResolvedValue(data)
  vi.mocked(api.scanDependenciesOnline).mockResolvedValue(data)
  await store.compare()
  await store.analyze()
  await store.analyze(true)
  const target = { repoPath: null, review }
  expect(api.getDependencyInsight).toHaveBeenCalledWith(target, store.selection.scope,
    { identity: row.identity, version: selection.version })
  expect(api.compareDependencies).toHaveBeenCalledWith(target, store.selection.scope)
  expect(api.analyzeDependencies).toHaveBeenCalledWith(target, store.selection.scope)
  expect(api.scanDependenciesOnline).toHaveBeenCalledWith(target, store.selection.scope,
    [{ identity: store.selection.identity, version: store.selection.version }])
  expect(store.selection.target).toEqual(target)
})
