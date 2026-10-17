import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcPrDiffViewer from '@/components/organisms/GcPrDiffViewer.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import GcCommitDiffPreview from '@/components/organisms/GcCommitDiffPreview.vue'
import GcDependencyDiffInsights from '@/components/organisms/GcDependencyDiffInsights.vue'
import GcDependencySettings from '@/components/molecules/GcDependencySettings.vue'
import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import GcDependencyPopover from '@/components/molecules/GcDependencyPopover.vue'
import { dependencyInsight, deferred } from '@/api/__tests__/dependencyInsightsFixtures'
import {
  advisoryConfigurationState, DEPENDENCY_INTEGRATION_COPY as COPY,
  DEPENDENCY_INSIGHTS_SCHEMA_VERSION, ADVISORY_CORPUS_ERROR_EVENT, ADVISORY_CORPUS_STATUS_EVENT,
  DEPENDENCY_DETAIL_COPY, DEPENDENCY_STATUS_COPY, DEPENDENCY_SUMMARY_COPY, dependencyLineKey,
} from '@/constants/dependencyInsights'
import { parseProviderPatch } from '@/composables/useProviderPatch'
import * as dependencyInsightsApi from '@/api/dependencyInsights'
import { advisoryCorpusStatus, corpusSyncOutcome, FIRST_SCHEDULER_GENERATION, scheduledCorpusSnapshot } from '@/api/__tests__/dependencyInsightsFixtures'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import { useSettingsStore } from '@/stores/settings'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { useShellStore } from '@/stores/shell'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'
import type { AdvisoryCorpusStatus, DiffLine, AdvisoryFreshness, DependencyAnalysisScope, DependencyInsightReport, DiffFile, ProviderChangedFile } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  analyzeDependencies: vi.fn(), getDependencyInsight: vi.fn(), scanDependenciesOnline: vi.fn(),
  getAdvisoryCorpusStatus: vi.fn(), getScheduledAdvisoryCorpusStatus: vi.fn(), syncAdvisoryCorpus: vi.fn(),
  resolveReviewTabRepository: vi.fn(), saveAppSettings: vi.fn(), getDiffContext: vi.fn(),
}))
const tauri = vi.hoisted(() => ({ isTauri: vi.fn(), listen: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@tauri-apps/api/core', async importOriginal => ({ ...await importOriginal<typeof import('@tauri-apps/api/core')>(), isTauri: tauri.isTauri }))
vi.mock('@tauri-apps/api/event', async importOriginal => ({ ...await importOriginal<typeof import('@tauri-apps/api/event')>(), listen: tauri.listen }))
enableAutoUnmount(afterEach)
afterEach(() => { vi.unstubAllGlobals(); document.body.innerHTML = '' })

const PATH = 'package.json'
const REPO = '/repo'
const HEAD = 'a'.repeat(40)
const BASE = 'b'.repeat(40)
const TAB = 'review-dependencies'
const CORPUS_BUDGET_BYTES = 1_073_741_824
const CONTENT = '{"dependencies":{"example":"^1.0.0"}}'
const PATCH = `@@ -1,1 +1,1 @@\n-${CONTENT}\n+${CONTENT}\n`
let statusHandler: ((event: { payload: unknown }) => void) | undefined
const scope: DependencyAnalysisScope = { selectionId: 'test-selection', generation: 1, headRevision: HEAD, baseRevision: BASE, ecosystems: ['npm', 'cratesIo'] }
const providerFile: ProviderChangedFile = {
  path: PATH, previousPath: null, kind: 'modified', additions: 1, deletions: 1, binary: false, patch: PATCH,
}
const historyFile: DiffFile = {
  oldPath: PATH, newPath: PATH, status: 'modified', binary: false, hunks: parseProviderPatch(PATCH),
  contextUnavailableReason: null,
  context: {
    id: 'history-context', target: { kind: 'treeToTree', oldSha: BASE, newSha: HEAD },
    oldPathBytes: Array.from(new TextEncoder().encode(PATH)), newPathBytes: Array.from(new TextEncoder().encode(PATH)),
    oldLineCount: 1, newLineCount: 1,
  },
}
function report(): DependencyInsightReport {
  const insight = dependencyInsight()
  const byteStart = CONTENT.indexOf(insight.declared.raw)
  insight.declared.span = { byteStart, byteEnd: byteStart + insight.declared.raw.length, line: 1, column: byteStart + 1 }
  return { schemaVersion: DEPENDENCY_INSIGHTS_SCHEMA_VERSION, scope, insights: [insight], provenance: [{ ecosystem: insight.identity.ecosystem, provenance: insight.provenance }], truncated: false }
}
function corpusStatus(): AdvisoryCorpusStatus {
  const status = advisoryCorpusStatus(2)
  return {
    ...status,
    occupiedBytes: 2, budgetBytes: CORPUS_BUDGET_BYTES,
    countsByEcosystem: [{ ecosystem: 'npm', count: 1 }, { ecosystem: 'cratesIo', count: 1 }],
  }
}
function validatedSnapshot(snapshot: ReturnType<typeof scheduledCorpusSnapshot>): ReturnType<typeof scheduledCorpusSnapshot> {
  expect(dependencyInsightsApi.validateScheduledCorpusSnapshot(snapshot)).toEqual(snapshot)
  return snapshot
}
function history() {
  return mount(GcRepositoryDiffPanel, {
    props: { file: historyFile, path: PATH, repoPath: REPO, comparison: 'fixture', focused: false },
    attachTo: document.body,
  })
}
beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} })
  expect(historyFile.hunks.length).toBeGreaterThanOrEqual(1)
  setActivePinia(createPinia())
  vi.clearAllMocks()
  tauri.isTauri.mockReset().mockReturnValue(false)
  tauri.listen.mockReset()
  statusHandler = undefined
  commands.analyzeDependencies.mockImplementation((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({ status: 'ok', data: { ...report(), scope: requestScope } }))
  commands.getDependencyInsight.mockResolvedValue({ status: 'ok', data: report().insights[0] })
  commands.getAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data: corpusStatus() })
  commands.getScheduledAdvisoryCorpusStatus.mockResolvedValue({ status: 'ok', data: null })
  commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'local', repoPath: REPO } })
  commands.saveAppSettings.mockResolvedValue({ status: 'ok', data: null })
  const workspace = useWorkspaceStore()
  workspace.tabs.push({ id: TAB, kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, review: {
    connectionId: 'account', remoteId: 'remote', fullPath: 'owner/repo', number: 1,
  }, label: 'Review', available: true })
})

describe('dependency integration', () => {
  it('publishes one analysis failure from a mounted consumer', async () => {
    commands.analyzeDependencies.mockResolvedValue({ status: 'error', error: { code: 'transport', message: 'Analysis failed' } })
    const owner = useDependencyInsightsStore()
    const analyze = vi.spyOn(owner, 'analyzeDiff')
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await flushPromises()
    expect(analyze).toHaveBeenCalledTimes(1)
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.filter(item => item.text === 'Analysis failed')).toHaveLength(1)
    wrapper.unmount()
  })
  it('registers and settles one popover inspection task without inline loading status', async () => {
    const wrapper = history()
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    expect(begin).toHaveBeenCalledTimes(1)
    expect(settle).toHaveBeenCalledTimes(1)
    expect(tasks.tasks).toHaveLength(0)
    expect(document.body.textContent).not.toContain(DEPENDENCY_STATUS_COPY.loading)
  })
  it('only fresh corpus is configured for every freshness and online toggle', () => {
    const freshness: readonly (AdvisoryFreshness | null)[] = ['fresh', 'stale', 'absent', 'invalid', null]
    const toggles = [false, true] as const
    const expectedCases = [
      'fresh:false', 'fresh:true', 'stale:false', 'stale:true',
      'absent:false', 'absent:true', 'invalid:false', 'invalid:true',
      'null:false', 'null:true',
    ]
    const checked: string[] = []
    for (const corpusFreshness of freshness) {
      for (const onlineScanEnabled of toggles) {
        const configuration = { detailStatus: 'unknown' as const, corpusFreshness, onlineScanEnabled }
        expect(advisoryConfigurationState(configuration)).toBe(corpusFreshness === 'fresh' ? 'configured' : 'notConfigured')
        expect(advisoryConfigurationState({ ...configuration, detailStatus: 'failed' })).toBe(corpusFreshness === 'fresh' || corpusFreshness === null ? 'failed' : 'notConfigured')
        expect(advisoryConfigurationState({ ...configuration, detailStatus: 'invalid' })).toBe(corpusFreshness === 'fresh' || corpusFreshness === null ? 'failed' : 'notConfigured')
        checked.push(`${corpusFreshness}:${onlineScanEnabled}`)
      }
    }
    expect(checked.length).toBeGreaterThanOrEqual(expectedCases.length)
    expect(checked).toEqual(expectedCases)
  })
  it('reruns open dependency analysis after corpus sync', async () => {
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await flushPromises()
    const initialAnalyses = commands.analyzeDependencies.mock.calls.length
    expect(initialAnalyses).toBeGreaterThanOrEqual(1)
    const store = useDependencyInsightsStore()
    commands.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: corpusSyncOutcome(corpusStatus()) })
    await store.loadCorpus({ ecosystems: ['npm', 'cratesIo'], budgetBytes: CORPUS_BUDGET_BYTES, force: false })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(initialAnalyses + 1)
    wrapper.unmount()
  })
  it('keeps resolved advisory states non-green after failed sync until a successful sync', async () => {
    const wrapper = history()
    await flushPromises()
    expect(wrapper.get('[data-dependency-token]').attributes('data-dependency-state')).toBe('clear')
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    wrapper.getComponent(GcDependencyPopover).vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    expect(document.querySelector('[data-security-status]')?.getAttribute('data-state')).toBe('clear')

    const store = useDependencyInsightsStore()
    store.publishCorpusSyncFailure(new Error('background sync failed'))
    await flushPromises()
    expect(store.corpus.status).toBe('failed')
    expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('failed')
    expect(wrapper.get('[data-dependency-token]').attributes('data-dependency-state')).toBe('failed')
    expect(document.querySelector('[data-security-status]')?.getAttribute('data-state')).toBe('failed')

    commands.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: corpusSyncOutcome(corpusStatus()) })
    await store.loadCorpus({ ecosystems: ['npm', 'cratesIo'], budgetBytes: CORPUS_BUDGET_BYTES, force: false })
    await flushPromises()
    expect(store.corpus.status).toBe('unknown')
    expect(wrapper.get('[data-dependency-token]').attributes('data-dependency-state')).toBe('clear')
    expect(document.querySelector('[data-security-status]')?.getAttribute('data-state')).toBe('clear')
  })
  it('keeps invalid sync refusals non-green after reading an older fresh corpus', async () => {
    const wrapper = history()
    await flushPromises()
    const store = useDependencyInsightsStore()
    store.publishCorpusSyncFailure({ code: 'dependency_insights_rejected', message: 'invalid advisory record',
      refusal: { kind: 'dependencyInsights', reason: 'advisoryRecordInvalid' } })
    await flushPromises()
    expect(store.corpus.status).toBe('invalid')
    await store.loadCorpus()
    await flushPromises()
    expect(store.corpus.data?.provenance.freshness).toBe('fresh')
    expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('invalid')
    expect(wrapper.get('[data-dependency-token]').attributes('data-dependency-state')).toBe('failed')
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    wrapper.getComponent(GcDependencyPopover).vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    expect(document.querySelector('[data-security-status]')?.getAttribute('data-state')).toBe('invalid')
    commands.syncAdvisoryCorpus.mockResolvedValue({ status: 'ok', data: corpusSyncOutcome(corpusStatus()) })
    await store.loadCorpus({ ecosystems: ['npm', 'cratesIo'], budgetBytes: CORPUS_BUDGET_BYTES, force: false })
    await flushPromises()
    expect(wrapper.get('[data-dependency-token]').attributes('data-dependency-state')).toBe('clear')
  })
  it('preserves a startup sync failure before the first dependency diff mounts', async () => {
    tauri.isTauri.mockReturnValue(true)
    let errorHandler: ((event: { payload: unknown }) => void) | undefined
    tauri.listen.mockImplementation((eventName: string, handler: (event: { payload: unknown }) => void) => {
      if (eventName === ADVISORY_CORPUS_ERROR_EVENT) errorHandler = handler
      return Promise.resolve(vi.fn())
    })
    const store = useDependencyInsightsStore()
    store.startCorpusEvents()
    await flushPromises()
    if (errorHandler === undefined) throw new Error('Corpus error listener required')
    const snapshot = validatedSnapshot(scheduledCorpusSnapshot(null, FIRST_SCHEDULER_GENERATION, 'startup sync failed'))
    errorHandler({ payload: snapshot })
    const wrapper = history()
    await flushPromises()
    expect(wrapper.get('[data-dependency-token]').attributes('data-dependency-state')).toBe('failed')
    expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('failed')
    wrapper.unmount()
    store.$dispose()
  })
  it('does not replay corpus syncs from periods when the consumer was ineligible', async () => {
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: 'README.md', hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await flushPromises()
    expect(commands.analyzeDependencies).not.toHaveBeenCalled()
    const store = useDependencyInsightsStore()
    store.completeCorpusSync()
    store.completeCorpusSync()
    await flushPromises()
    expect(commands.analyzeDependencies).not.toHaveBeenCalled()
    await wrapper.setProps({ context: { ...context, path: PATH } })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(1)
    store.completeCorpusSync()
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(2)
  })
  it('Coalesces queued corpus events into one analysis per opened diff', async () => {
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await flushPromises()
    const initial = commands.analyzeDependencies.mock.calls.length
    expect(initial).toBeGreaterThanOrEqual(1)
    const store = useDependencyInsightsStore()
    store.completeCorpusSync()
    store.completeCorpusSync()
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(initial + 1)
    wrapper.unmount()
  })
  it('Keeps a newer background failure when an older explicit sync succeeds', async () => {
    tauri.isTauri.mockReturnValue(true)
    let errorHandler: ((event: { payload: unknown }) => void) | undefined
    tauri.listen.mockImplementation((eventName: string, handler: (event: { payload: unknown }) => void) => {
      if (eventName === ADVISORY_CORPUS_ERROR_EVENT) errorHandler = handler
      return Promise.resolve(vi.fn())
    })
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await flushPromises()
    const initialAnalyses = commands.analyzeDependencies.mock.calls.length
    expect(initialAnalyses).toBeGreaterThanOrEqual(1)
    const response = deferred<{ status: 'ok'; data: ReturnType<typeof corpusSyncOutcome> }>()
    commands.syncAdvisoryCorpus.mockReturnValue(response.promise)
    const store = useDependencyInsightsStore()
    const pending = store.loadCorpus({ ecosystems: ['npm', 'cratesIo'], budgetBytes: CORPUS_BUDGET_BYTES, force: false })
    if (errorHandler === undefined) throw new Error('Corpus error listener required')
    const snapshot = validatedSnapshot(scheduledCorpusSnapshot(null, FIRST_SCHEDULER_GENERATION, 'background sync failed'))
    errorHandler({ payload: snapshot })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(initialAnalyses + 1)
    response.resolve({ status: 'ok', data: corpusSyncOutcome(corpusStatus()) })
    await pending
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(initialAnalyses + 1)
    expect(store.corpus.data).toBeNull()
    expect(store.corpus.status).toBe('failed')
    wrapper.unmount()
  })
  it('one corpus snapshot reruns each mounted consumer once', async () => {
    tauri.isTauri.mockReturnValue(true)
    tauri.listen.mockImplementation((eventName: string, handler: (event: { payload: unknown }) => void) => {
      if (eventName === ADVISORY_CORPUS_STATUS_EVENT) statusHandler = handler
      return Promise.resolve(vi.fn())
    })
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const consumers = [
      mount(GcDependencyDiffInsights, { props: { context } }),
      mount(GcDependencyDiffInsights, { props: { context } }),
    ]
    await flushPromises()
    expect(consumers.length).toBeGreaterThan(1)
    expect(tauri.listen.mock.calls.map(call => call[0])).toEqual([ADVISORY_CORPUS_STATUS_EVENT, ADVISORY_CORPUS_ERROR_EVENT])
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(consumers.length)
    const initialSelectionIds = commands.analyzeDependencies.mock.calls.map(call => (call[1] as DependencyAnalysisScope).selectionId)
    expect(new Set(initialSelectionIds).size).toBe(consumers.length)
    const initialStatusReads = commands.getAdvisoryCorpusStatus.mock.calls.length
    if (statusHandler === undefined) throw new Error('Corpus status listener required')
    const snapshot = validatedSnapshot(scheduledCorpusSnapshot(corpusStatus(), FIRST_SCHEDULER_GENERATION))
    statusHandler({ payload: snapshot })
    await flushPromises()
    expect(commands.getAdvisoryCorpusStatus).toHaveBeenCalledTimes(initialStatusReads)
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(initialSelectionIds.length + consumers.length)
    const rerunSelectionIds = commands.analyzeDependencies.mock.calls.slice(initialSelectionIds.length)
      .map(call => (call[1] as DependencyAnalysisScope).selectionId)
    expect(rerunSelectionIds.sort()).toEqual(initialSelectionIds.sort())
  })
  it('Scans only tokens visible in the opened diff after online lookup is enabled', async () => {
    const settings = useSettingsStore()
    settings.loaded = true
    const hidden = dependencyInsight()
    hidden.identity.name = 'hidden-package'
    hidden.identity.manifestPath = 'other/package.json'
    commands.analyzeDependencies.mockImplementation((_repo: string, requestScope: DependencyAnalysisScope) =>
      Promise.resolve({ status: 'ok', data: { ...report(), scope: requestScope, insights: [...report().insights, hidden] } }))
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await flushPromises()
    commands.scanDependenciesOnline.mockImplementation((_repo: string, requestScope: DependencyAnalysisScope) =>
      Promise.resolve({ status: 'ok', data: { ...report(), scope: requestScope } }))
    settings.settings.dependencyInsights.onlineScanEnabled = true
    settings.settings.dependencyInsights.offlineOnly = false
    await flushPromises()
    expect(commands.scanDependenciesOnline).toHaveBeenCalledTimes(1)
    const visible = commands.scanDependenciesOnline.mock.calls[0]?.[2]
    expect(visible).toHaveLength(1)
    expect(visible[0].identity.name).toBe('example')
    expect(visible.some((selector: { identity: { name: string } }) => selector.identity.name === hidden.identity.name)).toBe(false)
    wrapper.unmount()
  })
  it('Does not start an old online scan after the opened diff changes during offline analysis', async () => {
    const settings = useSettingsStore()
    settings.loaded = true
    settings.settings.dependencyInsights.onlineScanEnabled = true
    settings.settings.dependencyInsights.offlineOnly = false
    const old = deferred<{ status: 'ok'; data: DependencyInsightReport }>()
    commands.analyzeDependencies.mockReturnValueOnce(old.promise)
    commands.scanDependenciesOnline.mockImplementation((_repo: string, requestScope: DependencyAnalysisScope) =>
      Promise.resolve({ status: 'ok', data: { ...report(), scope: requestScope } }))
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await wrapper.setProps({ context: { ...context, headRevision: 'c'.repeat(HEAD.length) } })
    await flushPromises()
    old.resolve({ status: 'ok', data: { ...report(), scope } })
    await flushPromises()
    expect(commands.scanDependenciesOnline).toHaveBeenCalledTimes(1)
    expect((commands.scanDependenciesOnline.mock.calls[0]?.[1] as DependencyAnalysisScope).headRevision).toBe('c'.repeat(HEAD.length))
    wrapper.unmount()
  })
  it('reruns initial analysis online after persisted settings finish loading', async () => {
    const settings = useSettingsStore()
    settings.loading = true
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(1)
    expect(commands.scanDependenciesOnline).not.toHaveBeenCalled()
    commands.scanDependenciesOnline.mockImplementation((_repo: string, requestScope: DependencyAnalysisScope) =>
      Promise.resolve({ status: 'ok', data: { ...report(), scope: requestScope } }))
    settings.settings.dependencyInsights.onlineScanEnabled = true
    settings.settings.dependencyInsights.offlineOnly = false
    settings.loaded = true
    await flushPromises()
    expect(commands.scanDependenciesOnline).not.toHaveBeenCalled()
    settings.loading = false
    await flushPromises()
    expect(commands.scanDependenciesOnline).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })
  it('online lookup off banner opens general dependency settings', async () => {
    const wrapper = mount(GcDependencyDiffInsights, {
      props: { context: { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
        path: PATH, hunks: historyFile.hunks, surface: 'history' } },
    })
    await wrapper.get('[data-dependency-settings-link]').trigger('click')
    const shell = useShellStore()
    expect(shell.activeView).toBe('settings')
    expect(shell.settingsSection).toBe('general')
    wrapper.unmount()
  })
  it('analyzes the exact loaded revisions when comparison controls have changed', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO
    repository.diffTarget = { kind: 'treeToTree', oldSha: 'c'.repeat(40), newSha: 'd'.repeat(40) }
    repository.diffFiles = [historyFile]
    repository.diffFileSummaries = [{ oldPath: PATH, newPath: PATH, status: 'modified' }]
    repository.workingDiffPath = PATH
    repository.diffLoadState = 'ready'
    const wrapper = mount(GcDiffViewer, { attachTo: document.body })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledWith(
      { repoPath: REPO, review: null },
      expect.objectContaining({ headRevision: HEAD, baseRevision: BASE }),
    )
    expect(wrapper.findAll('[data-dependency-token]')).toHaveLength(1)
    expect(wrapper.get('[data-dependency-history]').text()).toBe(COPY.historyTag)
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    wrapper.getComponent(GcDependencyPopover).vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    expect(wrapper.getComponent(GcReviewDetailPane).text()).toContain(COPY.title)
    expect(wrapper.get('article').classes()).toContain('relative')
  })
  it.each([
    { target: { kind: 'treeToTree' as const, oldSha: BASE, newSha: HEAD }, baseRevision: BASE },
    { target: { kind: 'emptyTreeToTree' as const, newSha: HEAD }, baseRevision: null },
  ])('analyzes a $target.kind comparison when diff context is unavailable', async ({ target, baseRevision }) => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO
    repository.diffTarget = target
    repository.diffFiles = [{ ...historyFile, context: null, contextUnavailableReason: 'source exceeds context limit' }]
    repository.diffFileSummaries = [{ oldPath: PATH, newPath: PATH, status: 'modified' }]
    repository.workingDiffPath = PATH
    repository.diffLoadState = 'ready'
    const wrapper = mount(GcDiffViewer, { attachTo: document.body })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledWith(
      { repoPath: REPO, review: null },
      expect.objectContaining({ headRevision: HEAD, baseRevision }),
    )
    expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('unknown')
  })
  it('shows a failed analysis when a context-free comparison cannot be analyzed', async () => {
    commands.analyzeDependencies.mockRejectedValue(new Error('source exceeds analysis limit'))
    const repository = useRepositoryStore()
    repository.repoPath = REPO
    repository.diffTarget = { kind: 'treeToTree', oldSha: BASE, newSha: HEAD }
    repository.diffFiles = [{ ...historyFile, context: null, contextUnavailableReason: 'source exceeds context limit' }]
    repository.diffFileSummaries = [{ oldPath: PATH, newPath: PATH, status: 'modified' }]
    repository.workingDiffPath = PATH
    repository.diffLoadState = 'ready'
    const wrapper = mount(GcDiffViewer, { attachTo: document.body })
    await flushPromises()
    expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('failed')
    expect(useMessagesStore().items.some(item => item.text.includes('source exceeds analysis limit'))).toBe(true)
  })
  it.each([
    { target: { kind: 'treeToTree' as const, oldSha: BASE, newSha: HEAD }, baseRevision: BASE },
    { target: { kind: 'emptyTreeToTree' as const, newSha: HEAD }, baseRevision: null },
  ])('analyzes a context-free repository panel $target.kind comparison', async ({ target, baseRevision }) => {
    const wrapper = mount(GcRepositoryDiffPanel, { props: {
      file: { ...historyFile, context: null, contextUnavailableReason: 'source exceeds context limit' },
      path: PATH, repoPath: REPO, comparison: 'fixture', focused: false, target,
    }, attachTo: document.body })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledWith(
      { repoPath: REPO, review: null },
      expect.objectContaining({ headRevision: HEAD, baseRevision }),
    )
    expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('unknown')
  })
  it.each([
    { target: { kind: 'treeToTree' as const, oldSha: BASE, newSha: HEAD }, baseRevision: BASE },
    { target: { kind: 'emptyTreeToTree' as const, newSha: HEAD }, baseRevision: null },
  ])('analyzes a context-free commit preview $target.kind comparison', async ({ target, baseRevision }) => {
    const wrapper = mount(GcCommitDiffPreview, { props: {
      file: { ...historyFile, context: null, contextUnavailableReason: 'source exceeds context limit' },
      path: PATH, repoPath: REPO, target,
    }, attachTo: document.body })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledWith(
      { repoPath: REPO, review: null },
      expect.objectContaining({ headRevision: HEAD, baseRevision }),
    )
    expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('unknown')
  })
  it.each([
    { line: 'serde = { workspace = true }', token: '{ workspace = true }' },
    { line: 'serde = { "workspace" = true }', token: '{ "workspace" = true }' },
    { line: 'serde = { "\\u0077orkspace" = true }', token: '{ "\\u0077orkspace" = true }' },
    { line: "serde = { 'workspace' = true }", token: "{ 'workspace' = true }" },
    { line: 'serde = { workspace = true, features = ["derive"] }', token: '{ workspace = true, features = ["derive"] }' },
    { line: 'serde.workspace = true', token: 'true' },
    { line: 'workspace = true', token: 'workspace = true' },
  ])('decorates an inherited Cargo dependency at its member manifest line: $line', async ({ line, token }) => {
    const path = 'crates/cli/Cargo.toml'
    const data = report()
    const insight = dependencyInsight('serde')
    insight.identity = { ...insight.identity, ecosystem: 'cratesIo', manifestPath: path }
    insight.declared = {
      raw: '1.0', kind: 'inherited',
      span: { byteStart: line.indexOf(token), byteEnd: line.indexOf(token) + token.length,
        line: 1, column: line.indexOf(token) + 1 },
    }
    data.insights = [insight]
    data.provenance = [{ ecosystem: insight.identity.ecosystem, provenance: insight.provenance }]
    commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({
      status: 'ok', data: { ...data, scope: requestScope },
    }))
    const file = { ...historyFile, oldPath: path, newPath: path,
      hunks: parseProviderPatch(`@@ -1,1 +1,1 @@\n-${line}\n+${line}\n`) }
    const owner = useDependencyInsightsStore()
    const map = vi.spyOn(owner, 'mapDiff')
    const wrapper = mount(GcRepositoryDiffPanel, { props: {
      file, path, repoPath: REPO, comparison: 'workspace-inheritance', focused: false,
    }, attachTo: document.body })
    await flushPromises()
    expect(map.mock.calls.length).toBeGreaterThanOrEqual(1)
    const tokens = wrapper.findAll('[data-dependency-token]')
    expect(tokens).toHaveLength(1)
    expect(tokens[0]?.text()).toBe(token)
    expect(wrapper.find('[data-dependency-incomplete]').exists()).toBe(false)
    await tokens[0]?.trigger('click')
    await flushPromises()
    expect(wrapper.getComponent(GcDependencyPopover).props('insight')?.declared.raw).toBe('1.0')
  })
  it.each([
    'serde = { version = "2", features = ["workspace = true"] }',
    'serde = { version = "2", features = ["derive, workspace = true"] }',
    'serde = { version = "2", metadata = { workspace = true } }',
    'serde = { "workspace" = "true" }',
  ])('does not decorate inherited Cargo metadata without a workspace field: %s', async (line) => {
    const path = 'crates/cli/Cargo.toml'
    const token = line.slice(line.indexOf('{'))
    const data = report()
    const insight = dependencyInsight('serde')
    insight.identity = { ...insight.identity, ecosystem: 'cratesIo', manifestPath: path }
    insight.declared = {
      raw: '1.0', kind: 'inherited',
      span: { byteStart: line.indexOf(token), byteEnd: line.indexOf(token) + token.length,
        line: 1, column: line.indexOf(token) + 1 },
    }
    data.insights = [insight]
    data.provenance = [{ ecosystem: insight.identity.ecosystem, provenance: insight.provenance }]
    commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({
      status: 'ok', data: { ...data, scope: requestScope },
    }))
    const file = { ...historyFile, oldPath: path, newPath: path,
      hunks: parseProviderPatch(`@@ -1,1 +1,1 @@\n-${line}\n+${line}\n`) }
    const wrapper = mount(GcRepositoryDiffPanel, { props: {
      file, path, repoPath: REPO, comparison: 'workspace-inheritance', focused: false,
    }, attachTo: document.body })
    await flushPromises()
    expect(wrapper.findAll('[data-dependency-token]')).toHaveLength(0)
    expect(wrapper.find('[data-dependency-incomplete]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === COPY.spanUnavailable)).toBe(true)
  })
  it.each(['dismiss', 'clear'] as const)('does not republish incomplete mapping after %s', async action => {
    const data = report()
    data.insights[0]!.declared.span = null
    commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({
      status: 'ok', data: { ...data, scope: requestScope },
    }))
    const wrapper = history()
    await flushPromises()
    const messages = useMessagesStore()
    const warnings = messages.items.filter(item => item.text === COPY.spanUnavailable)
    expect(warnings).toHaveLength(1)
    await wrapper.setProps({ file: { ...historyFile, hunks: [...historyFile.hunks] } })
    await flushPromises()
    expect(messages.items.filter(item => item.text === COPY.spanUnavailable)).toEqual([
      expect.objectContaining({ count: 1 }),
    ])
    if (action === 'dismiss') messages.dismiss(warnings[0]!.id)
    else messages.clear()
    await wrapper.setProps({ file: { ...historyFile, hunks: historyFile.hunks.map(hunk => ({ ...hunk, lines: [...hunk.lines] })) } })
    await flushPromises()
    expect(wrapper.exists()).toBe(true)
    expect(messages.items.filter(item => item.text === COPY.spanUnavailable)).toHaveLength(0)
  })
  it('pr and history views use the same analysis contract', async () => {
    const pr = mount(GcPrDiffViewer, {
      props: { files: [providerFile], selectedPath: PATH, reviewTabId: TAB, headOid: HEAD, baseOid: BASE },
      attachTo: document.body,
    })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledWith(
      { repoPath: null, review: expect.objectContaining({ connectionId: 'account', remoteId: 'remote' }) },
      expect.objectContaining({ ...scope, selectionId: expect.any(String) }),
    )
    expect(commands.resolveReviewTabRepository).not.toHaveBeenCalled()
    expect(pr.findAll('[data-dependency-token]').length).toBeGreaterThanOrEqual(1)
    pr.unmount()
    commands.analyzeDependencies.mockClear()
    const committed = history()
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(1)
    expect(commands.analyzeDependencies).toHaveBeenCalledWith(
      { repoPath: REPO, review: null }, expect.objectContaining({ ...scope, selectionId: expect.any(String) }),
    )
    expect(committed.findAll('[data-dependency-token]').length).toBeGreaterThanOrEqual(1)
    const viewport = committed.get('.diff-viewport').element
    await committed.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    const popover = committed.getComponent(GcDependencyPopover)
    popover.vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    expect(committed.findAllComponents(GcReviewDetailPane)).toHaveLength(1)
    expect(committed.getComponent(GcDependencyDetailPane).text()).toContain('example')
    expect(committed.get('.diff-viewport').element).toBe(viewport)
  })
  it.each([null, REPO])('routes PR tab analysis through its review identity with context path %s', async (repoPath) => {
    const context: DependencyDiffContext = { repoPath, reviewTabId: TAB, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'pr' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    await flushPromises()
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(1)
    expect(commands.analyzeDependencies).toHaveBeenCalledWith(
      { repoPath: null, review: { connectionId: 'account', remoteId: 'remote', fullPath: 'owner/repo', number: 1 } },
      expect.objectContaining({ headRevision: HEAD, baseRevision: BASE }),
    )
    expect(wrapper.get('[role="status"]').attributes('data-state')).toBe('unknown')
    expect(commands.resolveReviewTabRepository).not.toHaveBeenCalled()
  })
  it('history view labels findings checked against current advisories', async () => {
    const wrapper = history()
    await flushPromises()
    expect(wrapper.get('[data-dependency-history]').text()).toBe(COPY.historyTag)
    expect(wrapper.get('[data-dependency-analysis]').classes()).not.toContain('text-green')
    expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('unknown')
    expect(wrapper.get('[data-dependency-online-status]').text()).toBe(COPY.onlineOff)
    expect(commands.scanDependenciesOnline).not.toHaveBeenCalled()
  })
  it('settings toggle disables online scan and the ui says so', async () => {
    const settings = useSettingsStore()
    settings.loaded = true
    const panel = mount(GcDependencySettings, {
      props: {
        enabled: settings.loaded && settings.settings.dependencyInsights.onlineScanEnabled && !settings.settings.dependencyInsights.offlineOnly,
        disabled: !settings.loaded || settings.busy,
        onChange: (enabled: boolean) => settings.setDependencyOnlineScan(enabled),
      },
    })
    expect(settings.settings.dependencyInsights.onlineScanEnabled).toBe(false)
    expect(panel.get('.gc-settings-description').text()).toBe(COPY.onlineDisabled)
    await panel.get('input').setValue(true)
    await flushPromises()
    expect(settings.settings.dependencyInsights.onlineScanEnabled).toBe(true)
    expect(settings.settings.dependencyInsights.offlineOnly).toBe(false)
    await panel.get('input').setValue(false)
    await flushPromises()
    expect(settings.settings.dependencyInsights.onlineScanEnabled).toBe(false)
    expect(settings.settings.dependencyInsights.offlineOnly).toBe(true)
    expect(panel.get('.gc-settings-description').text()).toBe(COPY.onlineDisabled)
    const diff = history()
    await flushPromises()
    expect(diff.get('[data-dependency-online-status]').text()).toBe(COPY.onlineOff)
    expect(commands.saveAppSettings).toHaveBeenLastCalledWith(expect.objectContaining({ dependencyInsights: settings.settings.dependencyInsights }))
    expect(commands.scanDependenciesOnline).not.toHaveBeenCalled()
  })
  it('reuses the existing review shell for dependency content', async () => {
    const wrapper = mount(GcReviewDetailPane, {
      props: { diff: historyFile, anchor: null, failed: false,
        viewerKey: TAB, reviewTabId: TAB, baseOid: BASE, headOid: HEAD },
      attachTo: document.body,
    })
    await flushPromises()
    expect(wrapper.findAll('[data-dependency-token]').length).toBeGreaterThanOrEqual(1)
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    wrapper.getComponent(GcDependencyPopover).vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    expect(wrapper.findAll('.review-detail-pane')).toHaveLength(1)
    expect(wrapper.getComponent(GcDependencyDetailPane).text()).toContain('example')
  })
  it('drops analysis from an earlier revision', async () => {
    const pending = deferred<{ status: 'ok'; data: DependencyInsightReport }>()
    commands.analyzeDependencies.mockReturnValueOnce(pending.promise)
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: historyFile.hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, { props: { context } })
    const nextHead = 'c'.repeat(40)
    const nextReport = report()
    nextReport.scope = { ...scope, headRevision: nextHead }
    for (const row of nextReport.insights) { row.provenance.freshness = 'stale'; row.status = 'stale' }
    commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({ status: 'ok', data: { ...nextReport, scope: requestScope } }))
    await wrapper.setProps({ context: { ...context, headRevision: nextHead } })
    await flushPromises()
    pending.resolve({ status: 'ok', data: report() })
    await flushPromises()
    expect(wrapper.get('[role="status"]').attributes('data-state')).toBe('stale')
  })
  it('selects duplicate package names by full report identity without another lookup', async () => {
    const data = report()
    const other = dependencyInsight()
    other.identity = { ...other.identity, manifestPath: 'packages/other/package.json', workspaceRoot: 'packages/other' }
    other.declared.raw = '^2.0.0'
    data.insights.unshift(other)
    commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({ status: 'ok', data: { ...data, scope: requestScope } }))
    commands.getDependencyInsight.mockResolvedValue({ status: 'error', error: { code: 'validation', message: 'ambiguous' } })
    const wrapper = history()
    await flushPromises()
    expect(wrapper.findAll('[data-dependency-token]').length).toBeGreaterThanOrEqual(1)
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    const popover = wrapper.getComponent(GcDependencyPopover)
    expect(popover.props('insight')?.identity.manifestPath).toBe(PATH)
    expect(popover.props('insight')?.declared.raw).toBe('^1.0.0')
    popover.vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    const store = useDependencyInsightsStore()
    expect(store.detail.data?.identity.manifestPath).toBe(PATH)
    expect(store.detail.status).toBe('clear')
    expect(commands.getDependencyInsight).not.toHaveBeenCalled()
  })
  it('does not emit details while the pinned selection report is refreshing', async () => {
    const settings = useSettingsStore()
    settings.loaded = true
    settings.settings.dependencyInsights.onlineScanEnabled = true
    settings.settings.dependencyInsights.offlineOnly = false
    const pending = deferred<{ status: 'ok'; data: DependencyInsightReport }>()
    commands.scanDependenciesOnline.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) =>
      Promise.resolve({ status: 'ok', data: { ...report(), scope: requestScope } }))
    commands.scanDependenciesOnline.mockReturnValueOnce(pending.promise)
    const wrapper = history()
    await flushPromises()
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    const popover = wrapper.getComponent(GcDependencyPopover)
    const scan = wrapper.find('[data-dependency-scan]')
    expect(scan).toBeDefined()
    await scan?.trigger('click')
    popover.vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    expect(wrapper.getComponent(GcDependencyDiffInsights).emitted('details')).toBeUndefined()
    expect(useDependencyInsightsStore().selection).toBeNull()
    expect(wrapper.findComponent(GcDependencyDetailPane).exists()).toBe(false)
    pending.resolve({ status: 'ok', data: report() })
    await flushPromises()
  })
  it('does not restore closed detail focus again on context changes or disposal', async () => {
    const wrapper = history()
    await flushPromises()
    const token = wrapper.get('[data-dependency-token]')
    await token.trigger('click')
    await flushPromises()
    wrapper.getComponent(GcDependencyPopover).vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    await wrapper.get(`[aria-label="${DEPENDENCY_DETAIL_COPY.close}"]`).trigger('click')
    await flushPromises()
    expect(document.activeElement).toBe(token.element)
    const editor = document.createElement('textarea')
    document.body.append(editor)
    editor.focus()
    useSettingsStore().settings.dependencyInsights.onlineScanEnabled = true
    await flushPromises()
    expect(document.activeElement).toBe(editor)
    wrapper.unmount()
    expect(document.activeElement).toBe(editor)
  })
  it.each(['escape', 'detailButton', 'shellButton'])('restores the mounted review token after %s closes dependency content', async action => {
    const wrapper = mount(GcReviewDetailPane, {
      props: { diff: historyFile, anchor: null, failed: false,
        viewerKey: TAB, reviewTabId: TAB, baseOid: BASE, headOid: HEAD },
      attachTo: document.body,
    })
    await flushPromises()
    const token = wrapper.get('[data-dependency-token]')
    const viewport = wrapper.get('.diff-viewport').element
    const scrollPosition = 37
    viewport.scrollTop = scrollPosition
    await token.trigger('click')
    await flushPromises()
    wrapper.getComponent(GcDependencyPopover).vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    expect(token.element.isConnected).toBe(true)
    if (action === 'escape') await wrapper.getComponent(GcDependencyDetailPane).trigger('keydown', { key: 'Escape' })
    else {
      const label = action === 'detailButton' ? DEPENDENCY_DETAIL_COPY.close : REVIEW_DETAIL_PANE_COPY.close
      await wrapper.get(`[aria-label="${label}"]`).trigger('click')
    }
    await flushPromises()
    expect(wrapper.findComponent(GcDependencyDetailPane).exists()).toBe(false)
    expect(wrapper.get('[data-dependency-token]').element).toBe(token.element)
    expect(wrapper.get('.diff-viewport').element).toBe(viewport)
    expect(viewport.scrollTop).toBe(scrollPosition)
    expect(document.activeElement).toBe(token.element)
    expect(wrapper.emitted('close')).toBeUndefined()
    const editor = document.createElement('textarea')
    document.body.append(editor)
    editor.focus()
    useSettingsStore().settings.dependencyInsights.onlineScanEnabled = true
    await flushPromises()
    expect(document.activeElement).toBe(editor)
  })

  it.each(['stale', 'truncated'])('keeps cached %s report selections non-green', async state => {
    const data = report()
    if (state === 'stale') {
      for (const row of data.insights) { row.provenance.freshness = 'stale'; row.status = 'stale' }
    }
    else data.truncated = true
    commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({ status: 'ok', data: { ...data, scope: requestScope } }))
    const wrapper = history()
    await flushPromises()
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    const popover = wrapper.getComponent(GcDependencyPopover)
    expect(document.querySelector('[data-security-status]')?.getAttribute('data-state')).toBe(state === 'stale' ? 'stale' : 'unknown')
    expect(document.querySelector('[data-security-status]')?.classList.contains('text-green')).toBe(false)
    popover.vm.$emit('details', dependencyInsight().identity)
    await flushPromises()
    expect(useDependencyInsightsStore().detail.status).toBe(state === 'stale' ? 'stale' : 'unknown')
    expect(wrapper.getComponent(GcDependencyDetailPane).find('.text-green').exists()).toBe(false)
  })

})

it('independent views use distinct selection identities and reject a mismatched response generation', async () => {
  const first = history()
  const second = history()
  await flushPromises()
  expect(commands.analyzeDependencies.mock.calls.length).toBeGreaterThanOrEqual(2)
  const firstScope = commands.analyzeDependencies.mock.calls[0]?.[1] as DependencyAnalysisScope
  const secondScope = commands.analyzeDependencies.mock.calls[1]?.[1] as DependencyAnalysisScope
  expect(firstScope.selectionId).not.toBe(secondScope.selectionId)
  expect(first.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('unknown')
  expect(second.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('unknown')
  commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({
    status: 'ok', data: { ...report(), scope: { ...requestScope, generation: requestScope.generation + 1 } },
  }))
  const third = history()
  await flushPromises()
  expect(third.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('invalid')
  expect(third.findAll('[data-dependency-token]')).toHaveLength(0)
})

it('a lockfile token selects its exact version through popover and details', async () => {
  const first = dependencyInsight()
  const second = dependencyInsight()
  if (first.resolved === null || second.resolved === null) throw new Error('Resolved fixtures required')
  second.resolved.version = '2.0.0'
  const content = '1.0.0 2.0.0'
  first.resolved.span = { byteStart: 0, byteEnd: 5, line: 1, column: 1 }
  second.resolved.span = { byteStart: 6, byteEnd: 11, line: 1, column: 7 }
  commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({
    status: 'ok', data: { ...report(), scope: requestScope, insights: [first, second] },
  }))
  const file = { ...historyFile, oldPath: 'pnpm-lock.yaml', newPath: 'pnpm-lock.yaml',
    hunks: parseProviderPatch(`@@ -1,1 +1,1 @@\n-${content}\n+${content}\n`) }
  const wrapper = mount(GcRepositoryDiffPanel, { props: {
    file, path: 'pnpm-lock.yaml', repoPath: REPO, comparison: 'versions', focused: false,
  }, attachTo: document.body })
  await flushPromises()
  const tokens = wrapper.findAll('[data-dependency-token]')
  expect(tokens.length).toBeGreaterThanOrEqual(2)
  const token = tokens.find(item => item.text() === '2.0.0')
  if (token === undefined) throw new Error('Version token required')
  await token.trigger('click')
  await flushPromises()
  const popover = wrapper.getComponent(GcDependencyPopover)
  expect(popover.props('insight')?.resolved?.version).toBe('2.0.0')
  popover.vm.$emit('details', second.identity)
  await flushPromises()
  expect(useDependencyInsightsStore().selection?.version).toBe('2.0.0')
  expect(useDependencyInsightsStore().detail.data?.resolved?.version).toBe('2.0.0')
  expect(commands.getDependencyInsight).not.toHaveBeenCalled()
})

it('keeps each bundle freshness on its token popover and cached detail selection', async () => {
  const data = report()
  const cargo = dependencyInsight('cargo-example')
  cargo.identity.ecosystem = 'cratesIo'
  cargo.identity.manifestPath = 'Cargo.toml'
  cargo.provenance.bundleRevisionSha256 = 'b'.repeat(64)
  cargo.provenance.freshness = 'stale'
  cargo.status = 'stale'
  data.insights.push(cargo)
  data.provenance.push({ ecosystem: cargo.identity.ecosystem, provenance: cargo.provenance })
  commands.analyzeDependencies.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) => Promise.resolve({
    status: 'ok', data: { ...data, scope: requestScope },
  }))
  const wrapper = history()
  await flushPromises()
  expect(wrapper.get('[data-dependency-analysis] [role="status"]').attributes('data-state')).toBe('stale')
  const tokens = wrapper.findAll('[data-dependency-token]')
  expect(tokens.length).toBeGreaterThanOrEqual(1)
  await wrapper.get('[data-dependency-token]').trigger('click')
  await flushPromises()
  const popover = wrapper.getComponent(GcDependencyPopover)
  expect(popover.props('insight')?.provenance).toEqual(dependencyInsight().provenance)
  expect(document.querySelector('[data-security-status]')?.getAttribute('data-state')).toBe('clear')
  popover.vm.$emit('details', dependencyInsight().identity)
  await flushPromises()
  expect(useDependencyInsightsStore().detail.status).toBe('clear')
  expect(useDependencyInsightsStore().detail.data?.provenance).toEqual(dependencyInsight().provenance)
  expect(commands.getDependencyInsight).not.toHaveBeenCalled()
})


it('dismisses earlier pinned evidence during a rescan and reopens the new bundle without a lookup', async () => {
  const settings = useSettingsStore()
  settings.loaded = true
  settings.settings.dependencyInsights.onlineScanEnabled = true
  settings.settings.dependencyInsights.offlineOnly = false
  const pending = deferred<{ status: 'ok'; data: DependencyInsightReport }>()
  let requested: DependencyAnalysisScope | null = null
  commands.scanDependenciesOnline.mockImplementationOnce((_repo: string, requestScope: DependencyAnalysisScope) =>
    Promise.resolve({ status: 'ok', data: { ...report(), scope: requestScope } }))
  commands.scanDependenciesOnline.mockImplementationOnce((_repo: string, scope: DependencyAnalysisScope) => {
    requested = scope
    return pending.promise
  })
  const wrapper = history()
  await flushPromises()
  expect(wrapper.findAll('[data-dependency-token]').length).toBeGreaterThanOrEqual(1)
  await wrapper.get('[data-dependency-token]').trigger('click')
  await flushPromises()
  expect(document.querySelector('[data-security-status]')?.getAttribute('data-state')).toBe('clear')
  const scan = wrapper.find('[data-dependency-scan]')
  if (scan === undefined) throw new Error('Scan control required')
  await scan.trigger('click')
  await flushPromises()
  expect(document.querySelector('[data-dependency-popover]')).toBeNull()
  const data = report()
  if (requested === null) throw new Error('Scan request required')
  data.scope = requested
  expect(data.insights.length).toBeGreaterThanOrEqual(1)
  for (const row of data.insights) {
    row.provenance.bundleRevisionSha256 = 'c'.repeat(64)
    row.provenance.freshness = 'stale'
    row.status = 'stale'
  }
  pending.resolve({ status: 'ok', data })
  await flushPromises()
  await wrapper.get('[data-dependency-token]').trigger('click')
  await flushPromises()
  expect(document.querySelector('[data-security-status]')?.getAttribute('data-state')).toBe('stale')
  expect(document.querySelector('[data-dependency-popover] [data-definition-value="revision"]')?.textContent).toContain('c'.repeat(64))
  expect(commands.getDependencyInsight).not.toHaveBeenCalled()
})


const MANIFEST_LINES = ['{', '  "name": "x",', '  "dependencies": {', '    "example": "^1.0.0"', '  }', '}']
const MANIFEST_PATCH = '@@ -2,1 +2,1 @@\n-  "name": "y",\n+  "name": "x",\n'
const EXPANDED_FIRST_LINE = 3
function manifestFile(): DiffFile {
  const bytes = (text: string) => Array.from(new TextEncoder().encode(text))
  return {
    oldPath: PATH, newPath: PATH, status: 'modified', binary: false, hunks: parseProviderPatch(MANIFEST_PATCH),
    contextUnavailableReason: null,
    context: {
      id: 'manifest-context', target: { kind: 'treeToTree', oldSha: BASE, newSha: HEAD },
      oldPathBytes: bytes(PATH), newPathBytes: bytes(PATH),
      oldLineCount: MANIFEST_LINES.length, newLineCount: MANIFEST_LINES.length,
    },
  }
}
function manifestReport(): DependencyInsightReport {
  const insight = dependencyInsight()
  const line = MANIFEST_LINES.findIndex(text => text.includes(insight.declared.raw)) + 1
  const lineStart = MANIFEST_LINES.slice(0, line - 1).reduce((total, text) => total + text.length + 1, 0)
  const column = MANIFEST_LINES[line - 1]!.indexOf(insight.declared.raw) + 1
  const byteStart = lineStart + column - 1
  insight.declared.span = { byteStart, byteEnd: byteStart + insight.declared.raw.length, line, column }
  return { ...report(), insights: [insight] }
}
function expandedContext(): DiffLine[] {
  return MANIFEST_LINES.slice(EXPANDED_FIRST_LINE - 1).map((content, index) => ({
    origin: 'context', oldLineno: EXPANDED_FIRST_LINE + index, newLineno: EXPANDED_FIRST_LINE + index,
    content, rawContent: Array.from(new TextEncoder().encode(content)),
  }))
}

describe('dependency decorations on expanded context lines', () => {
  it('decorates the dependency lines revealed by expanding unchanged lines like hunk lines', async () => {
    const data = manifestReport()
    const revealed = expandedContext()
    const expectedDecorated = data.insights.filter(insight =>
      revealed.some(line => line.newLineno === insight.declared.span?.line)).length
    expect(expectedDecorated).toBeGreaterThan(0)
    commands.analyzeDependencies.mockImplementation((_repo: string, requestScope: DependencyAnalysisScope) =>
      Promise.resolve({ status: 'ok', data: { ...data, scope: requestScope } }))
    commands.getDiffContext.mockResolvedValue({ status: 'ok', data: revealed })
    const wrapper = mount(GcRepositoryDiffPanel, {
      props: { file: manifestFile(), path: PATH, repoPath: REPO, comparison: 'fixture', focused: false },
      attachTo: document.body,
    })
    await flushPromises()
    expect(wrapper.findAll('[data-dependency-token]')).toHaveLength(0)
    await wrapper.get('[data-context-gap="1"] [data-context-down]').trigger('click')
    await flushPromises()
    expect(commands.getDiffContext).toHaveBeenCalledTimes(1)
    const tokens = wrapper.findAll('[data-dependency-token]')
    expect(tokens).toHaveLength(expectedDecorated)
    expect(tokens[0]!.attributes('data-dependency-name')).toBe(data.insights[0]!.identity.name)
    await tokens[0]!.trigger('click')
    await flushPromises()
    expect(document.querySelectorAll('[data-dependency-popover]')).toHaveLength(1)
  })
  it('maps expanded lines into the decorations handed to the diff slot', async () => {
    const data = manifestReport()
    const revealed = expandedContext()
    commands.analyzeDependencies.mockImplementation((_repo: string, requestScope: DependencyAnalysisScope) =>
      Promise.resolve({ status: 'ok', data: { ...data, scope: requestScope } }))
    let seen: ReadonlyMap<string, unknown> | undefined
    const context: DependencyDiffContext = { repoPath: REPO, reviewTabId: null, headRevision: HEAD, baseRevision: BASE,
      path: PATH, hunks: manifestFile().hunks, surface: 'history' }
    const wrapper = mount(GcDependencyDiffInsights, {
      props: { context },
      slots: { default: (slot: { decorations?: ReadonlyMap<string, unknown> }) => { seen = slot.decorations; return '' } },
    })
    await flushPromises()
    expect(seen).toBeUndefined()
    await wrapper.setProps({ context: { ...context, expandedLines: revealed } })
    await flushPromises()
    const expectedKeys = revealed
      .filter(line => data.insights.some(insight => insight.declared.span?.line === line.newLineno))
      .map(dependencyLineKey)
    expect(expectedKeys.length).toBeGreaterThan(0)
    expect([...(seen?.keys() ?? [])]).toEqual(expectedKeys)
    expect(commands.analyzeDependencies).toHaveBeenCalledTimes(1)
  })
})

describe('dependency header row', () => {
  it('renders one compact row with a status icon, summary, history tag, online chip and icon buttons', async () => {
    const wrapper = history()
    await flushPromises()
    const row = wrapper.get('[data-dependency-analysis]')
    expect(row.findAll('p')).toHaveLength(0)
    expect(row.get('[role="status"]').attributes('data-state')).toBe('unknown')
    expect(row.find('[role="status"] svg').exists()).toBe(true)
    const dependencyCount = report().insights.length
    expect(dependencyCount).toBeGreaterThan(0)
    expect(row.get('[data-dependency-summary]').text()).toBe(DEPENDENCY_SUMMARY_COPY.dependencies(dependencyCount))
    expect(row.get('[data-dependency-history]').text()).toBe(COPY.historyTag)
    expect(row.get('[data-dependency-online-status]').text()).toBe(COPY.onlineOff)
    expect(row.get('[data-dependency-online-status]').attributes('data-online')).toBe('false')
    const settings = row.get('[data-dependency-settings-link]')
    expect(settings.attributes('aria-label')).toBe(COPY.openDependencySettings)
    expect(settings.text()).toBe('')
    expect(settings.find('svg').exists()).toBe(true)
    expect(row.find('[data-dependency-scan]').exists()).toBe(false)
    expect(row.text()).not.toContain(COPY.history)
    expect(row.text()).not.toContain(COPY.onlineDisabled)
  })
  it('puts the explanatory copy in tooltips and offers the scan button once online lookup is on', async () => {
    const settings = useSettingsStore()
    settings.loaded = true
    settings.settings.dependencyInsights.onlineScanEnabled = true
    settings.settings.dependencyInsights.offlineOnly = false
    const wrapper = history()
    await flushPromises()
    const chip = wrapper.get('[data-dependency-online-status]')
    expect(chip.text()).toBe(COPY.onlineOn)
    expect(chip.attributes('data-online')).toBe('true')
    const scan = wrapper.get('[data-dependency-scan]')
    expect(scan.attributes('aria-label')).toBe(COPY.onlineScan)
    expect(scan.text()).toBe('')
    expect(document.querySelector('[data-gc-tooltip]')).toBeNull()
    chip.element.parentElement?.dispatchEvent(new MouseEvent('mouseenter'))
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).toBe(COPY.onlineEnabled)
  })
})
