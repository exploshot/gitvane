import { createPinia } from 'pinia'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import { GRAPH_COLUMN_DEFAULTS } from '@/constants/graphWorkspace'
import { INDEX_ROW_HEIGHT, physicalScroll } from '@/composables/useIndexedHistory'
import { INDEX_VISIBLE_ROW_PADDING } from '@/constants/indexedHistory'
import { GRAPH_HEAT_RANGE_LIMIT, GRAPH_INSIGHTS_COPY } from '@/constants/graphInsights'
import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getCommitRange: vi.fn(), getCommitPosition: vi.fn() }))
const insights = vi.hoisted(() => ({ dateMap: vi.fn(), dateSelection: vi.fn(), heatRange: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/composables/graphInsights', async importOriginal => ({
  ...await importOriginal<typeof import('@/composables/graphInsights')>(),
  graphInsightsIpc: insights,
}))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.useFakeTimers(); vi.resetAllMocks() })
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

function graph() {
  return mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'insights', seedFilter: null,
      commits, layout, refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div v-bind="$attrs" :data-commit-sha="commit.sha" />' },
    } },
  })
}

function readyHistory(): void {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    snapshot: 'snapshot', indexedCount: commits.length, totalCount: commits.length, isComplete: true,
  } })
  commands.getCommitRange.mockImplementation(async (_repo, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: commits.length, isComplete: true, layoutPending: false,
    nodes: commits.slice(start, start + count), layout: layout.slice(start, start + count),
  } }))
  insights.dateMap.mockResolvedValue({
    snapshot: 'snapshot', indexedCount: commits.length, earliestTimestamp: 100, latestTimestamp: 300,
    bins: [{ startTimestamp: 100, count: 1 }, { startTimestamp: 200, count: 2 }],
  })
  insights.dateSelection.mockResolvedValue({
    snapshot: 'snapshot', indexedCount: commits.length, fromTimestamp: 200, toTimestamp: 300,
    firstPosition: 1, lastPosition: 2,
  })
  insights.heatRange.mockImplementation(async (_repo, snapshot, start, count, metric) => ({
    snapshot, start, metric,
    points: Array.from({ length: count }, (_, offset) => ({ position: start + offset, value: 20 })),
  }))
}

it('loads optional heat only for visible indexed rows and brushes dates without a history rewalk', async () => {
  readyHistory()
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  expect(insights.dateMap).not.toHaveBeenCalled()
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(insights.dateMap).toHaveBeenCalledWith('/repo', 'snapshot')
  expect(wrapper.find('[data-ui="graph-insights.minimap"]').exists()).toBe(true)
  await wrapper.get('[data-ui="graph-insights.metric"]').setValue('churn')
  await vi.advanceTimersByTimeAsync(100)
  expect(insights.heatRange).toHaveBeenCalled()
  expect(wrapper.get('[data-commit-sha="0000000000000000000000000000000000000000"]').attributes('style')).toContain('linear-gradient')
  await wrapper.get('[data-ui="graph-insights.from"]').setValue('1')
  await vi.advanceTimersByTimeAsync(100)
  await nextTick()
  expect(insights.dateSelection).toHaveBeenCalledWith('/repo', 'snapshot', 200, 300)
  expect(wrapper.get('[data-ui="indexed-history-track"]').attributes('style')).toContain(`height: ${2 * INDEX_ROW_HEIGHT}px`)
  expect(wrapper.find('[data-commit-sha="0000000000000000000000000000000000000000"]').exists()).toBe(false)
})

it('renders an unavailable insight state once when the repository read fails', async () => {
  readyHistory()
  insights.dateMap.mockRejectedValue(new Error('repository missing'))
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(true)
  await wrapper.get('[data-ui="indexed-history-scroll"]').trigger('scroll')
  await vi.advanceTimersByTimeAsync(500)
  expect(insights.dateMap).toHaveBeenCalledTimes(1)
  expect(insights.heatRange).not.toHaveBeenCalled()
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
  insights.dateMap.mockResolvedValue({
    snapshot: 'snapshot', indexedCount: commits.length, earliestTimestamp: 100,
    latestTimestamp: 300, bins: [{ startTimestamp: 100, count: 1 }],
  })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(true)
  expect(wrapper.find('[data-ui="graph-insights.minimap"]').exists()).toBe(false)
})

it('rejects an unordered minimap before applying date bounds', async () => {
  readyHistory()
  insights.dateMap.mockResolvedValue({
    snapshot: 'snapshot', indexedCount: commits.length, earliestTimestamp: 100,
    latestTimestamp: 300, bins: [{ startTimestamp: 200, count: 1 }, { startTimestamp: 100, count: 2 }],
  })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(true)
  expect(insights.dateSelection).not.toHaveBeenCalled()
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
  insights.dateMap.mockResolvedValue({
    snapshot: 'snapshot', indexedCount: commits.length, earliestTimestamp: 100,
    latestTimestamp: 300, bins: [{ startTimestamp: 100, count: 2 }, { startTimestamp: 300, count: 1 }],
  })
  insights.dateSelection.mockResolvedValue({
    snapshot: 'snapshot', indexedCount: commits.length,
    fromTimestamp: 100, toTimestamp: 299, firstPosition: 0, lastPosition: 2,
  })
  const wrapper = graph()
  await vi.advanceTimersByTimeAsync(50)
  await wrapper.get('[data-ui="graph-insights.toggle"]').trigger('click')
  await vi.advanceTimersByTimeAsync(0)
  await wrapper.get('[data-ui="graph-insights.to"]').setValue('0')
  await vi.advanceTimersByTimeAsync(100)
  expect(wrapper.find('[data-commit-sha="0000000000000000000000000000000000000002"]').exists()).toBe(false)
  const hidden = wrapper.get('[data-index-row="1"]')
  expect(hidden.attributes('aria-label')).toBe(GRAPH_INSIGHTS_COPY.excluded)
  await hidden.trigger('focusin')
  await hidden.trigger('keydown', { key: 'Enter' })
  expect(wrapper.emitted('select')).toBeUndefined()
})

it('keeps overlay requests and mounted rows bounded at the 100k history fixture', async () => {
  readyHistory()
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    snapshot: 'snapshot', indexedCount: SCALE_COMMITS, totalCount: SCALE_COMMITS, isComplete: true,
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
  insights.dateMap.mockResolvedValue({
    snapshot: 'snapshot', indexedCount: SCALE_COMMITS, earliestTimestamp: 100,
    latestTimestamp: 100, bins: [{ startTimestamp: 100, count: SCALE_COMMITS }],
  })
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
