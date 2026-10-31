import { createPinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick, ref, type PropType } from 'vue'

import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import GcGraphInsights from '@/components/organisms/GcGraphInsights.vue'
import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { GRAPH_COLUMN_DEFAULTS } from '@/constants/graphWorkspace'
import { INDEX_ROW_HEIGHT, physicalScroll } from '@/composables/useIndexedHistory'
import { INDEX_ACTIVITY_OPERATION, INDEX_VISIBLE_ROW_PADDING } from '@/constants/indexedHistory'
import { GRAPH_HEAT_RANGE_LIMIT, GRAPH_HEAT_REQUEST_DELAY_MS, GRAPH_INSIGHTS_COPY, GRAPH_MINIMAP_MAX_BINS } from '@/constants/graphInsights'
import { graphDateBounds } from '@/composables/graphInsights'
import { IpcApiError } from '@/api/ipcResult'
import { refChangeRecaptureDelayMs } from '@/utils/ipcError'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getCommitRange: vi.fn(), getCommitPosition: vi.fn(), getJobProgress: vi.fn() }))
const insights = vi.hoisted(() => ({ dateMap: vi.fn(), dateSelection: vi.fn(), heatRange: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/composables/graphInsights', async importOriginal => ({
  ...await importOriginal<typeof import('@/composables/graphInsights')>(),
  graphInsightsIpc: insights,
}))
enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.useFakeTimers()
  vi.resetAllMocks()
  commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: {
    job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null,
  } }))
})
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

const commits = [100, 200, 300].map((timestamp, index) => ({
  ...childCommit,
  sha: index.toString(16).padStart(40, '0'),
  parents: [],
  author: { ...childCommit.author, timestamp },
  committer: { ...childCommit.committer, timestamp },
}))
const layout = commits.map((commit, row) => ({ sha: commit.sha, row, lane: 0, edges: [] }))
const SCALE_COMMITS = 100_001
const SCALE_DEEP_POSITION = 100_000
const TEST_VIEWPORT_HEIGHT = 560
const HISTORY_SETTLE_MS = 50

function dateMapFixture(timestamps: number[]) {
  if (timestamps.length === 0) throw new Error('date fixture is empty')
  const earliestTimestamp = Math.min(...timestamps)
  const latestTimestamp = Math.max(...timestamps)
  const span = latestTimestamp - earliestTimestamp + 1
  const count = Math.min(span, GRAPH_MINIMAP_MAX_BINS)
  const bins = Array.from({ length: count }, (_, index) => ({
    startTimestamp: earliestTimestamp + Math.ceil(span * index / count), count: 0,
  }))
  for (const timestamp of timestamps) {
    const index = Math.floor((timestamp - earliestTimestamp) * count / span)
    const bin = bins[index]
    if (bin === undefined) throw new Error('date fixture bin is missing')
    bin.count += 1
  }
  return { snapshot: 'snapshot', indexedCount: timestamps.length, earliestTimestamp, latestTimestamp, bins }
}

const COMMIT_DATE_MAP = dateMapFixture(commits.map(commit => commit.author.timestamp))
const middleCommit = commits[1]
if (middleCommit === undefined) throw new Error('middle commit fixture is missing')
const MIDDLE_DATE_BIN = Math.floor((middleCommit.author.timestamp - COMMIT_DATE_MAP.earliestTimestamp)
  * COMMIT_DATE_MAP.bins.length / (COMMIT_DATE_MAP.latestTimestamp - COMMIT_DATE_MAP.earliestTimestamp + 1))
function fixtureBounds(fromBin: number, toBin: number): [number, number] {
  const bounds = graphDateBounds(COMMIT_DATE_MAP, fromBin, toBin)
  if (bounds === null) throw new Error('date fixture bounds are missing')
  return bounds
}
const MIDDLE_TO_END = fixtureBounds(MIDDLE_DATE_BIN, COMMIT_DATE_MAP.bins.length - 1)
const START_TO_MIDDLE = fixtureBounds(0, MIDDLE_DATE_BIN)

const GraphWithInsightsHeader = defineComponent({
  props: { repositoryKey: { type: String as PropType<string | null>, default: '/repo' } },
  setup(props) {
    const enabled = ref(false)
    const status = ref('off')
    return () => h('div', [
      h(GcCommitGraphHeader, { widths: GRAPH_COLUMN_DEFAULTS }, {
        trailing: () => [
          h(GcIconButton, {
            'data-ui': 'graph-insights.toggle', icon: 'scanSearch',
            label: enabled.value ? GRAPH_INSIGHTS_COPY.hide : GRAPH_INSIGHTS_COPY.show,
            'aria-pressed': enabled.value,
            onClick: () => { enabled.value = !enabled.value },
          }),
          enabled.value && status.value === 'unavailable' ? h('span', { 'data-ui': 'graph-insights.unavailable' }) : null,
        ],
      }),
      h(GcIndexedCommitGraph, {
        repositoryKey: props.repositoryKey, contextKey: 'insights', seedFilter: null,
        commits, layout, refsBySha: new Map(), selectedSha: null, now: 0,
        widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
        worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
        enabled: enabled.value,
        'onUpdate:enabled': (value: boolean) => { enabled.value = value },
        onInsightsStatus: (value: string) => { status.value = value },
      }),
    ])
  },
})

function graph(pinia = createPinia()) {
  return mount(GraphWithInsightsHeader, {
    global: { plugins: [pinia], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div v-bind="$attrs" :data-commit-sha="commit.sha" />' },
    } },
  })
}

function readyHistory(): void {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'snapshot', indexedCount: commits.length, totalCount: commits.length, isComplete: true,
  } })
  commands.getCommitRange.mockImplementation(async (_repo, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: commits.length, isComplete: true, layoutPending: false,
    nodes: commits.slice(start, start + count), layout: layout.slice(start, start + count),
  } }))
  insights.dateMap.mockResolvedValue({ status: 'ready', data: COMMIT_DATE_MAP })
  insights.dateSelection.mockResolvedValue({ status: 'ready', data: {
    refs: [], snapshot: 'snapshot', indexedCount: commits.length,
    fromTimestamp: MIDDLE_TO_END[0], toTimestamp: MIDDLE_TO_END[1],
    firstPosition: 1, lastPosition: 2,
  } })
  insights.heatRange.mockImplementation(async (_repo, snapshot, start, count, metric) => ({
    status: 'ready', data: {
      snapshot, start, metric,
      points: Array.from({ length: count }, (_, offset) => ({ position: start + offset, value: 20 })),
    },
  }))
}

it('uses a labelled icon control for history insights', () => {
  const wrapper = graph()
  const toggle = wrapper.get('[data-ui="graph-insights.toggle"]')
  expect(toggle.attributes('aria-label')).toBe(GRAPH_INSIGHTS_COPY.show)
  expect(toggle.attributes('title')).toBeUndefined()
  expect(wrapper.findAllComponents(GcTooltip).find(tooltip => tooltip.find('[data-ui="graph-insights.toggle"]').exists())?.props('text')).toBe(GRAPH_INSIGHTS_COPY.show)
  expect(toggle.attributes('aria-pressed')).toBe('false')
  expect(toggle.classes()).not.toContain('absolute')
  expect(toggle.element.closest('[data-graph-header]')).not.toBeNull()
  expect(toggle.find('svg').exists()).toBe(true)
  expect(toggle.text()).toBe('')
})

it('keeps one toggle in the column header while insights open and close', async () => {
  const wrapper = graph()
  const toggle = wrapper.get('[data-ui="graph-insights.toggle"]')
  await toggle.trigger('click')
  expect(wrapper.getComponent(GcGraphInsights).props('enabled')).toBe(true)
  expect(wrapper.findAll('[data-ui="graph-insights.toggle"]')).toHaveLength(1)
  expect(toggle.attributes('aria-pressed')).toBe('true')
  expect(toggle.attributes('aria-label')).toBe(GRAPH_INSIGHTS_COPY.hide)
  expect(toggle.attributes('title')).toBeUndefined()
  expect(wrapper.findAllComponents(GcTooltip).find(tooltip => tooltip.find('[data-ui="graph-insights.toggle"]').exists())?.props('text')).toBe(GRAPH_INSIGHTS_COPY.hide)
  await toggle.trigger('click')
  expect(wrapper.getComponent(GcGraphInsights).props('enabled')).toBe(false)
  expect(toggle.attributes('aria-pressed')).toBe('false')
  expect(toggle.attributes('aria-label')).toBe(GRAPH_INSIGHTS_COPY.show)
})

it('routes a history index failure to messages while keeping the graph surface', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: { code: 'unsupported', message: 'Index service unavailable' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  expect(wrapper.find('[data-ui="indexed-history.unavailable"]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="indexed-history-scroll"]').exists()).toBe(true)
  expect(useMessagesStore().items.some(item => item.text === 'Index service unavailable')).toBe(true)
})

// see NGG-1964
it('retains both indexed history messages across code changes, navigation and unmount until indexing succeeds', async () => {
  commands.getCommitIndexStatus.mockImplementation(() => new Promise(() => {}))
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.repoPath = '/repo'
  repository.commitIndexError = { code: 'git', message: 'First index failure' }
  const wrapper = graph(pinia)
  await nextTick()
  const messages = useMessagesStore(pinia)
  const key = 'history-index:/repo'
  const first = messages.items.find(item => item.key === key)
  expect(first).toBeDefined()

  repository.commitIndexError = { code: 'transport', message: 'Second index failure' }
  await nextTick()
  expect(messages.items.filter(item => item.ownerKey === key)).toMatchObject([
    { id: first?.id, count: 1, text: 'First index failure', failure: { code: 'git' } },
    { count: 1, text: 'Second index failure', failure: { code: 'transport' } },
  ])

  await wrapper.setProps({ repositoryKey: '/other' })
  expect(messages.items.filter(item => item.ownerKey === key)).toHaveLength(2)
  wrapper.unmount()
  expect(messages.items.filter(item => item.ownerKey === key)).toHaveLength(2)
  expect(first?.action?.disabled?.()).toBe(true)

  const reopened = graph(pinia)
  await nextTick()
  expect(first?.action?.disabled?.()).toBe(false)
  repository.commitIndexError = null
  await nextTick()
  expect(messages.items.filter(item => item.ownerKey === key)).toHaveLength(2)
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'recovered', indexedCount: 0, totalCount: 0, isComplete: true,
  } })
  await messages.act(first!.id)
  await vi.advanceTimersByTimeAsync(0)
  expect(messages.items.filter(item => item.ownerKey === key)).toHaveLength(0)
  reopened.unmount()
})

// see NGG-1964
it('keeps startup and status index messages separate while sharing a Background jobs failure', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: {
    code: 'transport', message: 'Status index failure',
  } })
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.repoPath = '/repo'
  repository.commitIndexError = { code: 'git', message: 'Startup index failure' }
  const wrapper = graph(pinia)
  const messages = useMessagesStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures).toHaveLength(1)
  const messageId = messages.items[0]!.id
  const failureId = tasks.failures[0]!.id
  await vi.advanceTimersByTimeAsync(0)
  expect(messages.items).toMatchObject([
    { id: messageId, key: 'history-index:/repo', text: 'Startup index failure', failure: { code: 'git' } },
    { text: 'Status index failure', failure: { code: 'transport' } },
  ])
  expect(tasks.failures).toMatchObject([{ id: failureId, messageKey: 'history-index:/repo' }])
  expect(messages.items[0]?.action?.disabled?.()).toBe(false)
  expect(tasks.failures[0]?.retry?.available()).toBe(true)

  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'recovered', indexedCount: 0, totalCount: 0, isComplete: true,
  } })
  await messages.act(messageId)
  await vi.advanceTimersByTimeAsync(0)
  expect(messages.items).toHaveLength(0)
  expect(tasks.failures).toHaveLength(0)
  expect(repository.commitIndexError).toBeNull()
  wrapper.unmount()
})

// see NGG-1964
it('keeps graph startup and backend activity failures separate through graph recovery', async () => {
  commands.getCommitIndexStatus.mockImplementation(() => new Promise(() => {}))
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.repoPath = '/repo'
  repository.commitIndexError = { code: 'git', message: 'Index request failed' }
  const wrapper = graph(pinia)
  await nextTick()
  const messages = useMessagesStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures).toHaveLength(1)
  const first = messages.items[0]!
  const failureId = tasks.failures[0]!.id
  expect(first.key).toBe('history-index:/repo')
  expect(tasks.failures[0]?.messageKey).toBe(first.key)
  expect(first.action).toBeDefined()

  const activityFailureId = tasks.recordFailure({ kind: 'indexing', repoPath: '/repo', identityKey: INDEX_ACTIVITY_OPERATION },
    'Background index failed', null)
  expect(messages.items).toHaveLength(2)
  expect(tasks.failures).toHaveLength(2)
  expect(messages.items.find(item => item.id === first.id)).toMatchObject({ key: first.key, count: 1, text: 'Index request failed' })
  expect(tasks.failures.find(item => item.id === failureId)?.retry).not.toBeNull()
  expect(tasks.failures.find(item => item.id === activityFailureId)?.retry).toBeNull()

  repository.commitIndexError = null
  await nextTick()
  expect(messages.items).toHaveLength(2)
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'recovered', indexedCount: 0, totalCount: 0, isComplete: true,
  } })
  await messages.act(first.id)
  await vi.advanceTimersByTimeAsync(0)
  expect(messages.items).toMatchObject([{ text: 'Background index failed' }])
  expect(tasks.failures).toMatchObject([{ id: activityFailureId, message: 'Background index failed' }])
  messages.dismiss(messages.items[0]!.id)
  expect(messages.items).toHaveLength(0)
  expect(tasks.failures).toHaveLength(0)
  wrapper.unmount()
})

it('shows reindexed history after an earlier startup index request fails', async () => {
  readyHistory()
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  store.commitIndexError = { code: 'git', message: 'Previous snapshot stopped' }
  const wrapper = graph(pinia)
  await vi.advanceTimersByTimeAsync(HISTORY_SETTLE_MS)
  expect(wrapper.find('[data-ui="indexed-history.unavailable"]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="indexed-history-scroll"]').exists()).toBe(true)
})

it('loads optional heat only for visible indexed rows and brushes dates without a history rewalk', async () => {
  readyHistory()
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  expect(insights.dateMap).not.toHaveBeenCalled()
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(insights.dateMap).toHaveBeenCalledWith('/repo', 'snapshot',
    expect.objectContaining({ queryKey: expect.stringContaining('graph-date-map:'), sequence: 1 }),
    expect.any(Object), expect.any(Function), expect.any(Function))
  expect(wrapper.find('[data-ui="graph-insights.minimap"]').exists()).toBe(true)
  await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
  await vi.advanceTimersByTimeAsync(100)
  expect(insights.heatRange).toHaveBeenCalled()
  expect(wrapper.get('[data-commit-sha="0000000000000000000000000000000000000000"]').attributes('style')).toContain('linear-gradient')
  await wrapper.get('[data-ui="graph-insights.from"]').setValue(String(MIDDLE_DATE_BIN))
  await vi.advanceTimersByTimeAsync(100)
  await nextTick()
  expect(MIDDLE_TO_END).toEqual([198, 300])
  expect(insights.dateSelection).toHaveBeenCalledWith('/repo', 'snapshot', 198, 300,
    expect.objectContaining({ queryKey: expect.stringContaining('graph-date-selection:'), sequence: 3 }),
    expect.any(Object), expect.any(Function), expect.any(Function))
  expect(wrapper.get('[data-ui="indexed-history-track"]').attributes('style')).toContain(`height: ${2 * INDEX_ROW_HEIGHT}px`)
  expect(wrapper.find('[data-commit-sha="0000000000000000000000000000000000000000"]').exists()).toBe(false)
})

it('renders an insight error once when the repository read fails', async () => {
  readyHistory()
  insights.dateMap.mockRejectedValue(new Error('repository missing'))
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.detail ?? '')).toContain('repository missing')
  expect(wrapper.find('[data-ui="graph-insights.error"]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(false)
  await wrapper.get('[data-ui="indexed-history-scroll"]').trigger('scroll')
  await vi.advanceTimersByTimeAsync(500)
  expect(insights.dateMap).toHaveBeenCalledTimes(1)
  expect(insights.heatRange).not.toHaveBeenCalled()
})

it.each(['repository_not_found', 'remote_peer_closed'] as const)('shows %s from index status as unavailable', async code => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: { code, message: 'repository missing' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(wrapper.get('[data-ui="graph-insights.unavailable"]').text()).toBe('')
  expect(wrapper.find('[data-ui="graph-insights.error"]').exists()).toBe(false)
  expect(insights.dateMap).not.toHaveBeenCalled()
})

it.each(['remote_protocol', 'repository_not_in_session'] as const)('keeps %s from index status as an insight error', async code => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'error', error: { code, message: 'request refused' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain('request refused')
  expect(wrapper.find('[data-ui="graph-insights.error"]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(false)
})

it('shows repository loss from the indexed range as unavailable', async () => {
  readyHistory()
  commands.getCommitRange.mockResolvedValue({ status: 'error', error: { code: 'repository_not_found', message: 'repository missing' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(wrapper.get('[data-ui="graph-insights.unavailable"]').text()).toBe('')
  expect(insights.dateMap).not.toHaveBeenCalled()
})

const insightReadStages = ['dateMap', 'dateSelection', 'heatRange'] as const
it('covers every graph insight read stage', () => {
  expect(insightReadStages.length).toBeGreaterThan(0)
})

it.each(insightReadStages)('waits for %s submission before polling', async insight => {
  readyHistory()
  const pinia = createPinia()
  const tasks = useBackgroundTasksStore(pinia)
  const submitted = vi.spyOn(tasks, 'submitted')
  let resolve!: (value: unknown) => void
  const pending = new Promise<unknown>(done => { resolve = done })
  if (insight === 'dateMap') insights.dateMap.mockReturnValueOnce(pending)
  const wrapper = graph(pinia)
  await vi.advanceTimersByTimeAsync(HISTORY_SETTLE_MS)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  if (insight !== 'dateMap') {
    submitted.mockClear()
    if (insight === 'dateSelection') {
      insights.dateSelection.mockReturnValueOnce(pending)
      await wrapper.get('[data-ui="graph-insights.to"]').setValue(String(MIDDLE_DATE_BIN))
    } else {
      insights.heatRange.mockReturnValueOnce(pending)
      await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
    }
    await vi.advanceTimersByTimeAsync(GRAPH_HEAT_REQUEST_DELAY_MS)
  }
  expect(insights[insight]).toHaveBeenCalled()
  await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
  expect(submitted).not.toHaveBeenCalled()
  expect(commands.getJobProgress).not.toHaveBeenCalled()
  if (insight === 'dateMap') resolve({ status: 'ready', data: COMMIT_DATE_MAP })
  else if (insight === 'dateSelection') resolve({ status: 'ready', data: {
    refs: [], snapshot: 'snapshot', indexedCount: commits.length,
    fromTimestamp: START_TO_MIDDLE[0], toTimestamp: START_TO_MIDDLE[1], firstPosition: 0, lastPosition: 1,
  } })
  else resolve({ status: 'ready', data: { snapshot: 'snapshot', start: 0, metric: 'churn',
    points: Array.from({ length: commits.length }, (_, position) => ({ position, value: 20 })) } })
  await vi.advanceTimersByTimeAsync(0)
  expect(submitted).toHaveBeenCalledOnce()
})

it.each(insightReadStages)('recaptures history when %s observes changed references', async insight => {
  readyHistory()
  let statusReads = 0
  commands.getCommitIndexStatus.mockImplementation(async () => ({ status: 'ok', data: {
    refs: [], snapshot: ++statusReads === 1 ? 'snapshot' : 'recaptured',
    indexedCount: commits.length, totalCount: commits.length, isComplete: true,
  } }))
  insights.dateMap.mockImplementation(async (_repo, snapshot) => ({ status: 'ready', data: {
    ...COMMIT_DATE_MAP, snapshot,
  } }))
  insights.heatRange.mockImplementation(async (_repo, snapshot, start, count, metric) => ({
    status: 'ready', data: { snapshot, start, metric,
      points: Array.from({ length: count }, (_, offset) => ({ position: start + offset, value: 20 })) },
  }))
  insights[insight].mockRejectedValueOnce(new IpcApiError({
    code: TRANSIENT_ERROR_CODE.repositoryMetadataChanged, message: 'references changed',
  }))
  const pinia = createPinia()
  const wrapper = graph(pinia)
  await vi.advanceTimersByTimeAsync(HISTORY_SETTLE_MS)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  if (insight === 'dateSelection') {
    await wrapper.get('[data-ui="graph-insights.to"]').setValue(String(MIDDLE_DATE_BIN))
    await vi.advanceTimersByTimeAsync(GRAPH_HEAT_REQUEST_DELAY_MS)
  } else if (insight === 'heatRange') {
    await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
    await vi.advanceTimersByTimeAsync(GRAPH_HEAT_REQUEST_DELAY_MS)
  }
  expect(insights[insight]).toHaveBeenCalled()
  await vi.advanceTimersByTimeAsync(refChangeRecaptureDelayMs(1) + GRAPH_HEAT_REQUEST_DELAY_MS)
  expect(statusReads).toBe(2)
  expect(commands.getCommitIndexStatus).toHaveBeenNthCalledWith(2, '/repo', null, true)
  expect(insights.dateMap).toHaveBeenCalledWith('/repo', 'recaptured',
    expect.any(Object), expect.any(Object), expect.any(Function), expect.any(Function))
  expect(wrapper.getComponent(GcGraphInsights).props('snapshot')).toBe('recaptured')
  expect(useMessagesStore(pinia).items.filter(item => item.severity === 'error')).toHaveLength(0)
})

it.each(insightReadStages)('shows %s protocol rejection as an error', async insight => {
  readyHistory()
  insights[insight].mockRejectedValueOnce(new IpcApiError({ code: 'remote_protocol', message: 'protocol mismatch' }))
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  if (insight === 'dateSelection') {
    await wrapper.get('[data-ui="graph-insights.to"]').setValue(String(MIDDLE_DATE_BIN))
    await vi.advanceTimersByTimeAsync(100)
  }
  if (insight === 'heatRange') {
    await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
    await vi.advanceTimersByTimeAsync(100)
  }
  const message = useMessagesStore().items.filter(item => item.severity === 'error').at(-1)
  expect(message?.detail).toContain('protocol mismatch')
  expect(message?.action?.label).toBe(BACKGROUND_TASK_COPY.retry)
  expect(message?.action?.disabled?.()).toBe(false)
  if (insight === 'dateSelection') insights.dateSelection.mockResolvedValueOnce({ status: 'ready', data: {
    refs: [], snapshot: 'snapshot', indexedCount: commits.length,
    fromTimestamp: START_TO_MIDDLE[0], toTimestamp: START_TO_MIDDLE[1], firstPosition: 0, lastPosition: 1,
  } })
  await message?.action?.run()
  await vi.advanceTimersByTimeAsync(GRAPH_HEAT_REQUEST_DELAY_MS)
  expect(insights[insight]).toHaveBeenCalledTimes(2)
  expect(useMessagesStore().items.some(item => item.id === message?.id)).toBe(false)
  expect(wrapper.find('[data-ui="graph-insights.error"]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(false)
})

it('shows a date map scope refusal as an error', async () => {
  readyHistory()
  insights.dateMap.mockRejectedValueOnce(new IpcApiError({ code: 'repository_not_in_session', message: 'scope refused' }))
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.detail ?? '')).toContain('scope refused')
  expect(wrapper.find('[data-ui="graph-insights.error"]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(false)
})

it('renders a typed unavailable heat outcome', async () => {
  readyHistory()
  insights.heatRange.mockResolvedValueOnce({ status: 'unavailable', data: { reason: 'remoteSession' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
  await vi.advanceTimersByTimeAsync(100)
  expect(wrapper.get('[data-ui="graph-insights.unavailable"]').text()).toBe('')
})

it('removes loaded row heat after a later heat range becomes unavailable', async () => {
  readyHistory()
  insights.heatRange.mockResolvedValueOnce({ status: 'ready', data: {
    snapshot: 'snapshot', start: 0, metric: 'churn', points: [{ position: 0, value: 20 }],
  } }).mockResolvedValueOnce({ status: 'unavailable', data: { reason: 'remoteSession' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
  await vi.advanceTimersByTimeAsync(100)
  const row = wrapper.get('[data-commit-sha="0000000000000000000000000000000000000000"]')
  expect(row.attributes('style')).toContain('linear-gradient')
  await vi.advanceTimersByTimeAsync(100)
  expect(insights.heatRange).toHaveBeenCalledTimes(2)
  expect(wrapper.get('[data-ui="graph-insights.unavailable"]').text()).toBe('')
  expect(row.attributes('style')).not.toContain('linear-gradient')
})

it('removes row heat and date selection when a date read becomes unavailable', async () => {
  readyHistory()
  insights.dateSelection.mockResolvedValueOnce({ status: 'ready', data: {
    refs: [], snapshot: 'snapshot', indexedCount: commits.length,
    fromTimestamp: MIDDLE_TO_END[0], toTimestamp: MIDDLE_TO_END[1],
    firstPosition: 1, lastPosition: 2,
  } }).mockResolvedValueOnce({ status: 'unavailable', data: { reason: 'remoteSession' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
  await vi.advanceTimersByTimeAsync(100)
  const row = wrapper.get('[data-commit-sha="0000000000000000000000000000000000000000"]')
  expect(row.attributes('style')).toContain('linear-gradient')
  await wrapper.get('[data-ui="graph-insights.from"]').setValue(String(MIDDLE_DATE_BIN))
  await vi.advanceTimersByTimeAsync(100)
  expect(wrapper.get('[data-ui="indexed-history-track"]').attributes('style')).toContain(`height: ${2 * INDEX_ROW_HEIGHT}px`)
  await wrapper.get('[data-ui="graph-insights.to"]').setValue(String(MIDDLE_DATE_BIN))
  await vi.advanceTimersByTimeAsync(100)
  expect(wrapper.get('[data-ui="graph-insights.unavailable"]').text()).toBe('')
  expect(wrapper.get('[data-commit-sha="0000000000000000000000000000000000000000"]').attributes('style')).not.toContain('linear-gradient')
  expect(wrapper.get('[data-ui="indexed-history-track"]').attributes('style')).toContain(`height: ${commits.length * INDEX_ROW_HEIGHT}px`)
})

it('renders a typed unavailable date map outcome', async () => {
  readyHistory()
  insights.dateMap.mockResolvedValueOnce({ status: 'unavailable', data: { reason: 'repository' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(wrapper.get('[data-ui="graph-insights.unavailable"]').text()).toBe('')
})

it('renders a typed unavailable date selection outcome', async () => {
  readyHistory()
  insights.dateSelection.mockResolvedValueOnce({ status: 'unavailable', data: { reason: 'remoteSession' } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.to"]').setValue(String(MIDDLE_DATE_BIN))
  await vi.advanceTimersByTimeAsync(100)
  expect(wrapper.get('[data-ui="graph-insights.unavailable"]').text()).toBe('')
})

it('keeps insights unavailable when the repository disappears', async () => {
  readyHistory()
  const wrapper = graph()
  await wrapper.setProps({ repositoryKey: null })
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(true)
  expect(insights.dateMap).not.toHaveBeenCalled()
})

it('ignores an old heat failure after insights are restarted', async () => {
  readyHistory()
  const pending: { reject?: (reason?: unknown) => void } = {}
  insights.heatRange.mockImplementationOnce(() => new Promise((_resolve, reject) => { pending.reject = reject }))
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  const toggle = wrapper.get('[data-ui="graph-insights.toggle"]')
  await toggle.trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
  await vi.advanceTimersByTimeAsync(100)
  expect(insights.heatRange).toHaveBeenCalledTimes(1)
  await toggle.trigger('click')
  await toggle.trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(wrapper.find('[data-ui="graph-insights.minimap"]').exists()).toBe(true)
  expect(pending.reject).toBeDefined()
  pending.reject?.(new Error('old repository read'))
  await vi.advanceTimersByTimeAsync(0)
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(false)
})

it('rejects an inconsistent minimap response before showing repository data', async () => {
  readyHistory()
  insights.dateMap.mockResolvedValue({ status: 'ready', data: {
    refs: [], snapshot: 'snapshot', indexedCount: commits.length, earliestTimestamp: 100,
    latestTimestamp: 300, bins: [{ startTimestamp: 100, count: 1 }],
  } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  const message = useMessagesStore().items.filter(item => item.severity === 'error').at(-1)
  expect(message?.detail).toBe(GRAPH_INSIGHTS_COPY.invalid)
  expect(wrapper.find('[data-ui="graph-insights.error"]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="graph-insights.minimap"]').exists()).toBe(false)
  insights.dateMap.mockResolvedValue({ status: 'ready', data: COMMIT_DATE_MAP })
  expect(message?.action?.label).toBe(BACKGROUND_TASK_COPY.retry)
  await message?.action?.run()
  await vi.advanceTimersByTimeAsync(0)
  expect(insights.dateMap).toHaveBeenCalledTimes(2)
  expect(useMessagesStore().items.some(item => item.id === message?.id)).toBe(false)
  expect(wrapper.find('[data-ui="graph-insights.minimap"]').exists()).toBe(true)
})

it('rejects an unordered minimap before applying date bounds', async () => {
  readyHistory()
  const bins = COMMIT_DATE_MAP.bins.map((bin, index) => index === 0
    ? { ...bin, startTimestamp: COMMIT_DATE_MAP.latestTimestamp }
    : bin)
  expect(bins.length).toBeGreaterThan(1)
  insights.dateMap.mockResolvedValue({ status: 'ready', data: {
    ...COMMIT_DATE_MAP, bins,
  } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.detail ?? '')).toBe(GRAPH_INSIGHTS_COPY.invalid)
  expect(wrapper.find('[data-ui="graph-insights.error"]').exists()).toBe(false)
  expect(insights.dateSelection).not.toHaveBeenCalled()
})

it('rejects a floor rounded minimap start before showing repository data', async () => {
  readyHistory()
  const map = dateMapFixture([0, 1, 100])
  const bins = map.bins.map((bin, index) => index === 1 ? { ...bin, startTimestamp: 1 } : bin)
  expect(bins.length).toBeGreaterThan(1)
  insights.dateMap.mockResolvedValue({ status: 'ready', data: { ...map, bins } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.detail ?? '')).toBe(GRAPH_INSIGHTS_COPY.invalid)
  expect(wrapper.find('[data-ui="graph-insights.error"]').exists()).toBe(false)
  expect(wrapper.find('[data-ui="graph-insights.minimap"]').exists()).toBe(false)
})

it('hides out-of-range commits inside a nonmonotonic history span', async () => {
  readyHistory()
  const unordered = [commits[0], commits[2], commits[1]]
    .filter((node): node is (typeof commits)[number] => node !== undefined)
  expect(unordered.length).toBe(commits.length)
  commands.getCommitRange.mockImplementation(async (_repo, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: commits.length, isComplete: true, layoutPending: false,
    nodes: unordered.slice(start, start + count),
    layout: unordered.slice(start, start + count).map((node, offset) => ({ sha: node.sha, row: start + offset, lane: 0, edges: [] })),
  } }))
  insights.dateMap.mockResolvedValue({ status: 'ready', data: COMMIT_DATE_MAP })
  insights.dateSelection.mockResolvedValue({ status: 'ready', data: {
    refs: [], snapshot: 'snapshot', indexedCount: commits.length,
    fromTimestamp: START_TO_MIDDLE[0], toTimestamp: START_TO_MIDDLE[1],
    firstPosition: 0, lastPosition: 2,
  } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.to"]').setValue(String(MIDDLE_DATE_BIN))
  await vi.advanceTimersByTimeAsync(100)
  expect(wrapper.find('[data-commit-sha="0000000000000000000000000000000000000002"]').exists()).toBe(false)
  const hidden = wrapper.get('[data-index-row="1"]')
  expect(hidden.attributes('aria-label')).toBe(GRAPH_INSIGHTS_COPY.excluded)
  await hidden.trigger('focusin')
  await hidden.trigger('keydown', { key: 'Enter' })
  expect(wrapper.getComponent(GcIndexedCommitGraph).emitted('select')).toBeUndefined()
})

it('keeps overlay requests and mounted rows bounded at the 100k history fixture', async () => {
  readyHistory()
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'snapshot', indexedCount: SCALE_COMMITS, totalCount: SCALE_COMMITS, isComplete: true,
  } })
  commands.getCommitRange.mockImplementation(async (_repo, { snapshot, start, count }) => {
    const nodes = Array.from({ length: Math.min(count, SCALE_COMMITS - start) }, (_, offset) => ({
      ...childCommit, sha: (start + offset).toString(16).padStart(40, '0'),
    }))
    return { status: 'ok', data: {
      snapshot, start, indexedCount: SCALE_COMMITS, isComplete: true, layoutPending: false,
      nodes, layout: nodes.map((node, offset) => ({ sha: node.sha, row: start + offset, lane: 0, edges: [] })),
    } }
  })
  insights.dateMap.mockResolvedValue({ status: 'ready', data: {
    refs: [], snapshot: 'snapshot', indexedCount: SCALE_COMMITS, earliestTimestamp: 100,
    latestTimestamp: 100, bins: [{ startTimestamp: 100, count: SCALE_COMMITS }],
  } })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.metric"]').setValue('filesChanged')
  await vi.advanceTimersByTimeAsync(100)
  expect(insights.heatRange.mock.calls.length).toBeGreaterThan(0)
  expect(insights.heatRange.mock.calls.some(([, , start]) => start === 0)).toBe(true)
  const viewport = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  viewport.element.scrollTop = physicalScroll(SCALE_DEEP_POSITION * INDEX_ROW_HEIGHT, SCALE_COMMITS, TEST_VIEWPORT_HEIGHT)
  await viewport.trigger('scroll')
  await vi.advanceTimersByTimeAsync(150)
  const rows = wrapper.findAll('[data-index-row]')
  expect(rows.length).toBeGreaterThan(0)
  expect(rows.length).toBeLessThanOrEqual(Math.ceil(TEST_VIEWPORT_HEIGHT / INDEX_ROW_HEIGHT) + INDEX_VISIBLE_ROW_PADDING)
  const calls = insights.heatRange.mock.calls
  expect(calls.length).toBeGreaterThan(0)
  expect(calls.every(([, , , count]) => count > 0 && count <= GRAPH_HEAT_RANGE_LIMIT)).toBe(true)
  expect(insights.dateMap).toHaveBeenCalledTimes(1)
  viewport.element.scrollTop = 0
  await viewport.trigger('scroll')
  await vi.advanceTimersByTimeAsync(150)
  expect(insights.heatRange.mock.calls.filter(([, , start]) => start === 0).length).toBeGreaterThan(1)
})
