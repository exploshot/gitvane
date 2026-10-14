import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { defineComponent, h, ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import * as api from '@/api/dependencyInsights'
import { useSettingsStore } from '@/stores/settings'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { advisoryCorpusStatus, dependencyInsight, dependencySelection, dependencyComparison, dependencyScope, deferred, scheduledCorpusSnapshot, corpusSyncOutcome, partialCorpusSyncOutcome } from '@/api/__tests__/dependencyInsightsFixtures'
import { DEPENDENCY_DETAIL_COPY, DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES, DEPENDENCY_STATUS_COPY, dependencyLineKey } from '@/constants/dependencyInsights'
import type { DependencyTokenInteraction, DependencyDecorations } from '@/constants/dependencyInsights'
import type { AdvisoryCorpusStatus, DiffHunk, DiffLine } from '@/types/generated/bindings'

const LOCAL_TARGET: api.DependencyRepositoryTarget = { repoPath: '/repo', review: null }
const EXPECTED_SCANS_AFTER_AUTOMATIC_AND_MANUAL = 2

vi.mock('@/api/dependencyInsights', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/api/dependencyInsights')>(),
  analyzeDependencies: vi.fn(), scanDependenciesOnline: vi.fn(), getDependencyInsight: vi.fn(), compareDependencies: vi.fn(), getAdvisoryCorpusStatus: vi.fn(), syncAdvisoryCorpus: vi.fn(),
}))
beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  vi.mocked(api.getDependencyInsight).mockResolvedValue(dependencyInsight())
  vi.mocked(api.compareDependencies).mockResolvedValue(dependencyComparison())
  vi.mocked(api.getAdvisoryCorpusStatus).mockResolvedValue({ provenance: dependencyInsight().provenance,
    recordCount: 1, occupiedBytes: 1, budgetBytes: DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES, countsByEcosystem: [{ ecosystem: 'npm', count: 1 }] })
})

describe('GcDependencyDetailPane', () => {
  it('shows a corpus sync action on a never-synced profile after local analysis fails', async () => {
    const settings = useSettingsStore()
    settings.loaded = true
    const store = useDependencyInsightsStore()
    store.detail = { status: 'failed', data: null, message: 'local analysis failed', refusal: null }
    vi.mocked(api.getAdvisoryCorpusStatus).mockResolvedValue({
      provenance: { source: 'osvBulkExport', bundleRevisionSha256: null, fetchedAtMillis: null, freshness: 'absent' },
      recordCount: 0, occupiedBytes: 0, budgetBytes: DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES,
      countsByEcosystem: [{ ecosystem: 'npm', count: 0 }, { ecosystem: 'cratesIo', count: 0 }],
    })
    const wrapper = mount(GcDependencyDetailPane)
    await flushPromises()
    expect(wrapper.get('[data-advisory-configuration]').attributes('data-state')).toBe('notConfigured')
    expect(wrapper.get('[data-sync-corpus]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-sync-corpus]').text()).toContain('Sync')
    wrapper.unmount()
  })
  it('loads existing corpus status once when panes open', async () => {
    const pending = deferred<AdvisoryCorpusStatus>()
    vi.mocked(api.getAdvisoryCorpusStatus).mockReturnValue(pending.promise)
    const first = mount(GcDependencyDetailPane)
    const second = mount(GcDependencyDetailPane)
    expect(api.getAdvisoryCorpusStatus).toHaveBeenCalledTimes(1)
    const data: AdvisoryCorpusStatus = { provenance: dependencyInsight().provenance, recordCount: 3,
      occupiedBytes: 4096, budgetBytes: DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES, countsByEcosystem: [{ ecosystem: 'npm', count: 3 }] }
    pending.resolve(data)
    await flushPromises()
    expect(first.get('[data-definition-value="corpusFreshness"]').text()).toBe('Fresh')
    expect(second.get('[data-definition-value="corpusFreshness"]').text()).toBe('Fresh')
    first.unmount()
    second.unmount()
  })
  it('publishes one corpus failure when two panes share the failed request', async () => {
    vi.mocked(api.getAdvisoryCorpusStatus).mockRejectedValueOnce(new Error('Corpus unavailable'))
    const first = mount(GcDependencyDetailPane)
    const second = mount(GcDependencyDetailPane)
    await flushPromises()
    const entries = useMessagesStore().items.filter(item => item.text === 'Corpus unavailable')
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
    expect(useBackgroundTasksStore().failures.filter(item => item.message === 'Corpus unavailable')).toHaveLength(1)
    first.unmount()
    second.unmount()
  })
  it('publishes one detail failure across two panes', async () => {
    const store = useDependencyInsightsStore()
    const first = mount(GcDependencyDetailPane)
    const second = mount(GcDependencyDetailPane)
    vi.mocked(api.getDependencyInsight).mockRejectedValueOnce(new Error('Detail unavailable'))
    await store.select(dependencySelection())
    await flushPromises()
    const entries = useMessagesStore().items.filter(item => item.text === 'Detail unavailable')
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
    first.unmount()
    second.unmount()
  })

  it('publishes one comparison failure across two panes', async () => {
    const store = useDependencyInsightsStore()
    await store.select(dependencySelection())
    const first = mount(GcDependencyDetailPane)
    const second = mount(GcDependencyDetailPane)
    vi.mocked(api.compareDependencies).mockRejectedValueOnce(new Error('Comparison unavailable'))
    await store.compare()
    await flushPromises()
    const entries = useMessagesStore().items.filter(item => item.text === 'Comparison unavailable')
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
    first.unmount()
    second.unmount()
  })
  it('keeps manual corpus retry available after a scheduled failure and a status response', async () => {
    const settings = useSettingsStore()
    settings.loaded = true
    const store = useDependencyInsightsStore()
    const wrapper = mount(GcDependencyDetailPane)
    await flushPromises()
    store.receiveScheduledCorpus(scheduledCorpusSnapshot(null))
    await flushPromises()
    expect(wrapper.get('[data-advisory-configuration]').attributes('data-state')).toBe('failed')
    const retry = wrapper.get('[data-sync-corpus]')
    expect(retry.attributes('disabled')).toBeUndefined()
    const status = advisoryCorpusStatus()
    const statusPending = deferred<AdvisoryCorpusStatus>()
    vi.mocked(api.getAdvisoryCorpusStatus).mockReturnValue(statusPending.promise)
    const statusRequest = store.loadCorpus()
    await flushPromises()
    expect(retry.attributes('disabled')).toBeUndefined()
    statusPending.resolve(status)
    await statusRequest
    await flushPromises()
    expect(wrapper.get('[data-advisory-configuration]').attributes('data-state')).toBe('failed')
    expect(retry.attributes('disabled')).toBeUndefined()
    const pending = deferred<ReturnType<typeof corpusSyncOutcome>>()
    vi.mocked(api.syncAdvisoryCorpus).mockReturnValue(pending.promise)
    await retry.trigger('click')
    expect(api.syncAdvisoryCorpus).toHaveBeenCalledTimes(1)
    await flushPromises()
    expect(retry.attributes('disabled')).toBeDefined()
    pending.resolve(corpusSyncOutcome(status))
    await flushPromises()
    expect(retry.attributes('disabled')).toBeUndefined()
    wrapper.unmount()
  })
  it('detail pane opens without losing the diff scroll position', async () => {
    const line: DiffLine = { origin: 'context', content: 'example', oldLineno: 1, newLineno: 1, rawContent: [] }
    const hunk: DiffHunk = { header: '@@ -1,80 +1,80 @@', oldStart: 1, newStart: 1, oldLines: 80, newLines: 80, selection: null,
      lines: Array.from({ length: 80 }, (_, index) => ({ ...line, oldLineno: index + 1, newLineno: index + 1 })) }
    const decorations: DependencyDecorations = new Map([[dependencyLineKey(line), [{
      span: { byteStart: 0, byteEnd: 7, line: 1, column: 1 }, lineByteStart: 0, content: line.content,
      identity: dependencyInsight().identity, version: '1.0.0',
    }]]])
    const store = useDependencyInsightsStore()
    const Host = defineComponent({
      setup() {
        const open = ref(false)
        function onDependencyInteraction(interaction: DependencyTokenInteraction): void {
          if (interaction.event.type !== 'click') return
          void store.selectFromInteraction(LOCAL_TARGET, dependencyScope, interaction)
          open.value = true
        }
        return () => h('div', [
          h(GcVirtualDiff, { hunks: [hunk], decorations, onDependencyInteraction }),
          open.value ? h(GcDependencyDetailPane) : null,
        ])
      },
    })
    const wrapper = mount(Host, { attachTo: document.body })
    await flushPromises()
    const viewport = wrapper.get('.diff-viewport').element
    if (!(viewport instanceof HTMLElement)) throw new Error('Missing viewport')
    viewport.scrollTop = 24
    await wrapper.get('.diff-viewport').trigger('scroll')
    const focus = vi.spyOn(HTMLElement.prototype, 'focus')
    await wrapper.get('[data-dependency-token]').trigger('click')
    await flushPromises()
    expect(wrapper.findComponent(GcDependencyDetailPane).exists()).toBe(true)
    expect(wrapper.get('.diff-viewport').element).toBe(viewport)
    expect(viewport.scrollTop).toBe(24)
    expect(focus).toHaveBeenCalledWith({ preventScroll: true })
    expect(store.selection?.identity.name).toBe('example')
    focus.mockRestore()
    wrapper.unmount()
  })
  it('version comparison is an explicit action not automatic', async () => {
    const store = useDependencyInsightsStore()
    await store.select(dependencySelection())
    const wrapper = mount(GcDependencyDetailPane)
    await flushPromises()
    expect(api.compareDependencies).not.toHaveBeenCalled()
    await wrapper.get('[data-compare]').trigger('click')
    await flushPromises()
    expect(api.compareDependencies).toHaveBeenCalledTimes(1)
    expect(api.compareDependencies).toHaveBeenCalledWith(LOCAL_TARGET, store.selection?.scope)
    expect(store.comparison.status).toBe('unknown')
    expect(wrapper.text()).toContain('OSV-1')
    expect(wrapper.text()).not.toContain('Version selection is unavailable')
    wrapper.unmount()
  })
  it('reports all non-clear states without a green token', async () => {
    const store = useDependencyInsightsStore()
    await store.select(dependencySelection())
    const wrapper = mount(GcDependencyDetailPane)
    const states = Object.entries(DEPENDENCY_STATUS_COPY)
    expect(states.length).toBeGreaterThan(0)
    let checked = 0
    for (const [state, label] of states) {
      if (state === 'clear' || !(state in DEPENDENCY_STATUS_COPY)) continue
      switch (state) {
        case 'vulnerable': case 'unknown': case 'unsupported': case 'stale': case 'offline':
        case 'failed': case 'invalid': case 'absent': case 'loading':
          store.detail = { status: state, data: null, message: null, refusal: null }
          break
        default: throw new Error('Unhandled status')
      }
      await flushPromises()
      if (state === 'loading') {
        expect(wrapper.find('[data-security-status]').exists()).toBe(false)
        expect(useBackgroundTasksStore().tasks.some(task =>
          task.kind === 'component-progress' && task.subject === DEPENDENCY_DETAIL_COPY.securityLoading)).toBe(true)
        checked += 1
        continue
      }
      const status = wrapper.get('[data-security-status]')
      expect(status.text()).not.toContain(label)
      expect(status.classes()).not.toContain('text-green')
      checked += 1
    }
    expect(checked).toBeGreaterThan(0)
    wrapper.unmount()
  })
  it('separates unknown releases from clear security and shows per-record attribution', async () => {
    const data = dependencyInsight()
    data.status = 'vulnerable'
    data.findings = [{ identifier: { primary: 'OSV-1', aliases: ['CVE-1'] }, affectedVersions: ['3.0.0'], affectedRanges: [{ kind: 'semver', introduced: '0', fixed: null, lastAffected: '2.0.0', limit: '2.1.0' }],
      fixedVersions: [], severity: { kind: 'unavailable' }, summary: 'Finding',
      links: ['javascript:alert(1)', 'https://user:secret@osv.dev/vulnerability/OSV-1', 'https://osv.dev/vulnerability/OSV-1'],
      sourceLicence: 'CC-BY-4.0', withdrawn: false }]
    vi.mocked(api.getDependencyInsight).mockResolvedValue(data)
    await useDependencyInsightsStore().select(dependencySelection())
    const wrapper = mount(GcDependencyDetailPane)
    expect(wrapper.text()).toContain('CC-BY-4.0')
    expect(wrapper.text()).toContain('3.0.0')
    expect(wrapper.text()).toContain('Last affected (inclusive): 2.0.0')
    expect(wrapper.text()).toContain('Upper limit (exclusive): 2.1.0')
    expect(wrapper.text()).toContain('Unknown')
    expect(wrapper.get('[data-release-status]').text()).not.toContain('unavailable offline')
    expect(wrapper.get('[data-release-status]').classes()).not.toContain('text-green')
    const advisoryLinks = wrapper.findAll('a[href]')
    expect(advisoryLinks).toHaveLength(1)
    expect(advisoryLinks[0]?.attributes('href')).toBe('https://osv.dev/vulnerability/OSV-1')
    expect(advisoryLinks[0]?.attributes('rel')).toBe('noopener noreferrer')
    wrapper.unmount()
  })
  it('escape closes and restores focus without scrolling', async () => {
    const anchor = document.createElement('button')
    document.body.appendChild(anchor)
    const focus = vi.spyOn(anchor, 'focus')
    const wrapper = mount(GcDependencyDetailPane, { props: { returnFocusTo: anchor } })
    await wrapper.trigger('keydown', { key: 'Escape' })
    expect(wrapper.emitted('close')).toHaveLength(1)
    expect(focus).toHaveBeenCalledWith({ preventScroll: true })
    wrapper.unmount()
    anchor.remove()
  })
})

it('syncs only on explicit action and renders corpus freshness without a security verdict', async () => {
  const settings = useSettingsStore()
  settings.loaded = true
  const data = { provenance: dependencyInsight().provenance, recordCount: 3, occupiedBytes: 4096, budgetBytes: DEPENDENCY_INSIGHTS_DEFAULT_CORPUS_BUDGET_BYTES,
    countsByEcosystem: [{ ecosystem: 'npm' as const, count: 1 }, { ecosystem: 'cratesIo' as const, count: 2 }] }
  vi.mocked(api.syncAdvisoryCorpus).mockResolvedValue(corpusSyncOutcome(data))
  const wrapper = mount(GcDependencyDetailPane)
  await flushPromises()
  expect(api.syncAdvisoryCorpus).not.toHaveBeenCalled()
  await wrapper.get('[data-sync-corpus]').trigger('click')
  await flushPromises()
  expect(api.syncAdvisoryCorpus).toHaveBeenCalledTimes(1)
  expect(api.syncAdvisoryCorpus).toHaveBeenCalledWith({ ecosystems: settings.settings.dependencyInsights.enabledEcosystems,
    budgetBytes: settings.settings.dependencyInsights.corpusBudgetBytes, force: false })
  expect(wrapper.get('[data-definition-value="corpusFreshness"]').text()).toBe('Fresh')
  expect(useDependencyInsightsStore().corpus.status).toBe('unknown')
  expect(wrapper.text()).toContain(data.provenance.bundleRevisionSha256)
  expect(wrapper.text()).not.toContain(DEPENDENCY_STATUS_COPY.clear)
  wrapper.unmount()
})

it('renders imported ecosystem fresh beside failed ecosystem reason', async () => {
  const settings = useSettingsStore()
  settings.loaded = true
  const outcome = partialCorpusSyncOutcome()
  vi.mocked(api.syncAdvisoryCorpus).mockResolvedValue(outcome)
  const wrapper = mount(GcDependencyDetailPane)
  await flushPromises()
  await wrapper.get('[data-sync-corpus]').trigger('click')
  await flushPromises()
  expect(wrapper.get('[data-definition-value="corpusFreshness"]').text()).not.toBe('Partial')
  expect(wrapper.get('[data-definition-value="corpus-cratesIo"]').text()).toContain('Fresh')
  expect(wrapper.get('[data-definition-value="corpus-npm"]').text()).not.toContain('Download failed')
  expect(useMessagesStore().items.some(item => item.text === 'Download failed' && item.detail === 'unexpected HTTP status')).toBe(true)
  wrapper.unmount()
})

it('shows an unsynced selected ecosystem as unavailable after a subset sync', async () => {
  const settings = useSettingsStore()
  settings.loaded = true
  const store = useDependencyInsightsStore()
  const selected = dependencyInsight()
  selected.identity.ecosystem = 'cratesIo'
  store.selection = { ...dependencySelection(), identity: selected.identity }
  store.detail = { status: 'clear', data: selected, message: null, refusal: null }
  const outcome = corpusSyncOutcome(advisoryCorpusStatus())
  vi.mocked(api.syncAdvisoryCorpus).mockResolvedValue(outcome)
  await store.loadCorpus({ ecosystems: ['npm'], budgetBytes: outcome.status.budgetBytes, force: false })
  expect(store.corpusEcosystems).toHaveLength(1)
  expect(store.corpus.data?.provenance.freshness).toBe('fresh')
  const wrapper = mount(GcDependencyDetailPane)
  expect(wrapper.get('[data-advisory-configuration]').attributes('data-state')).toBe('notConfigured')
  wrapper.unmount()
})

it('renders both comparison sides with distinct bundle revisions and freshness', async () => {
  const store = useDependencyInsightsStore()
  await store.select(dependencySelection())
  const data = dependencyComparison()
  expect(data.headProvenance.length).toBeGreaterThanOrEqual(1)
  for (const bundle of data.headProvenance) {
    bundle.provenance.bundleRevisionSha256 = 'b'.repeat(64)
    bundle.provenance.freshness = 'stale'
  }
  data.introduced = []
  data.incomparable = [dependencyInsight().identity]
  vi.mocked(api.compareDependencies).mockResolvedValue(data)
  const wrapper = mount(GcDependencyDetailPane)
  await wrapper.get('[data-compare]').trigger('click')
  await flushPromises()
  const sides = wrapper.findAll('[data-comparison-evidence]')
  expect(sides.length).toBeGreaterThanOrEqual(2)
  expect(sides[0]?.text()).toContain('a'.repeat(64))
  expect(sides[0]?.text()).toContain('Fresh')
  expect(sides[1]?.text()).toContain('b'.repeat(64))
  expect(sides[1]?.text()).not.toContain('Stale')
  for (const side of sides) expect(side.find('.text-green').exists()).toBe(false)
  expect(wrapper.text()).not.toContain('no per-side advisory provenance')
  expect(store.comparison.status).toBe('stale')
  wrapper.unmount()
})

it('renders a redirected registry selection as unsupported after an unaffected public selection', async () => {
  const store = useDependencyInsightsStore()
  const wrapper = mount(GcDependencyDetailPane)
  const publicRow = dependencyInsight('public')
  vi.mocked(api.getDependencyInsight).mockResolvedValue(publicRow)
  await store.select(dependencySelection('public'))
  await flushPromises()
  expect(wrapper.get('[data-security-status]').text()).toContain(DEPENDENCY_STATUS_COPY.clear)
  const redirected = dependencyInsight('@company/private')
  redirected.identity.source = 'unsupported'
  redirected.resolved = null
  redirected.resolutionState = 'unsupportedSource'
  redirected.status = 'unsupported'
  redirected.releases.state = 'unsupported'
  vi.mocked(api.getDependencyInsight).mockResolvedValue(redirected)
  await store.select({ ...dependencySelection('@company/private'), identity: redirected.identity, version: null })
  await flushPromises()
  expect(api.getDependencyInsight).toHaveBeenCalledTimes(2)
  expect(wrapper.get('[data-security-status]').text()).not.toContain(DEPENDENCY_STATUS_COPY.unsupported)
  expect(useMessagesStore().items.some(item => item.text === DEPENDENCY_STATUS_COPY.unsupported)).toBe(true)
  expect(wrapper.get('[data-security-status]').classes()).not.toContain('text-green')
  expect(wrapper.text()).not.toContain(DEPENDENCY_STATUS_COPY.clear)
  expect(store.selection?.identity.source).toBe('unsupported')
  wrapper.unmount()
})


it('refreshes selected details explicitly and keeps online scan gated by settings', async () => {
  const store = useDependencyInsightsStore()
  await store.select(dependencySelection(), dependencyInsight())
  const scope = store.selection?.scope
  if (scope === undefined) throw new Error('Selection required')
  const row = dependencyInsight()
  row.releases = { state: 'known', latestWithinConstraint: '1.8.0', latestStableOverall: '2.0.0', majorUpgrade: true }
  const data = { schemaVersion: 2, scope, insights: [row],
    provenance: [{ ecosystem: row.identity.ecosystem, provenance: row.provenance }], truncated: false }
  vi.mocked(api.scanDependenciesOnline).mockResolvedValue(data)
  vi.mocked(api.analyzeDependencies).mockResolvedValue(data)
  const wrapper = mount(GcDependencyDetailPane)
  expect(api.analyzeDependencies).not.toHaveBeenCalled()
  expect(api.scanDependenciesOnline).not.toHaveBeenCalled()
  expect(wrapper.get('[data-scan-dependency]').attributes('disabled')).toBeDefined()
  await wrapper.get('[data-scan-dependency]').trigger('click')
  expect(api.scanDependenciesOnline).not.toHaveBeenCalled()
  const settings = useSettingsStore()
  settings.loaded = true
  settings.settings.dependencyInsights.offlineOnly = false
  settings.settings.dependencyInsights.onlineScanEnabled = true
  await flushPromises()
  await wrapper.get('[data-scan-dependency]').trigger('click')
  await flushPromises()
  expect(api.scanDependenciesOnline).toHaveBeenCalledTimes(EXPECTED_SCANS_AFTER_AUTOMATIC_AND_MANUAL)
  expect(wrapper.text()).toContain('1.8.0')
  expect(wrapper.text()).toContain('Major upgrade available')
  expect(wrapper.get('[data-definition-section="manifest"]').text()).toContain('package.json')
  expect(wrapper.get('[data-definition-section="manifest"]').text()).toContain('registry')
  await wrapper.get('[data-refresh-dependency]').trigger('click')
  await flushPromises()
  expect(api.analyzeDependencies).toHaveBeenCalledTimes(1)
  expect(store.detail.data).toEqual(row)
  wrapper.unmount()
})

it('keeps release comparisons separate from unknown security and hides unavailable releases', async () => {
  const store = useDependencyInsightsStore()
  const row = dependencyInsight()
  row.status = 'unknown'
  row.releases = { state: 'known', latestWithinConstraint: '1.9.0', latestStableOverall: '2.0.0', majorUpgrade: true }
  await store.select(dependencySelection(), row)
  const wrapper = mount(GcDependencyDetailPane)
  await flushPromises()
  expect(wrapper.text()).toContain('1.9.0')
  expect(wrapper.text()).toContain('2.0.0')
  expect(wrapper.text()).toContain('Major upgrade available')
  expect(wrapper.get('[data-security-status]').classes()).not.toContain('text-green')
  await store.select(dependencySelection(), { ...row, releases: { ...row.releases, state: 'unknown' } })
  await flushPromises()
  expect(wrapper.text()).not.toContain('1.9.0')
  expect(wrapper.text()).not.toContain('2.0.0')
  expect(wrapper.text()).not.toContain('Major upgrade available')
  wrapper.unmount()
})
