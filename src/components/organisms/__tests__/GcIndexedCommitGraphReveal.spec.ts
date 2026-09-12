import * as graphLayout from '@/composables/useCommitGraphLayout'
import { h, markRaw, nextTick } from 'vue'
import { createPinia } from 'pinia'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import { INDEX_ROW_HEIGHT, logicalScroll, physicalScroll } from '@/composables/useIndexedHistory'
import type { CommitNode } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getCommitRange: vi.fn(), getCommitPosition: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.useFakeTimers(); vi.resetAllMocks() })
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals() })
const TOTAL = 1_000_000
const OLD_POSITION = 500_000
function commitAt(index: number): CommitNode {
  return { ...childCommit, sha: index.toString(16).padStart(40, '0'), parents: [], summary: `Indexed commit ${index}` }
}

it('automatically reveals and hydrates an old branch target through its indexed position', async () => {
  const target = commitAt(OLD_POSITION)
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'million', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: OLD_POSITION })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: TOTAL, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'tab-one', seedFilter: null,
      commits: Array.from({ length: 5000 }, (_, index) => commitAt(index)),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphList: true,
      GcCommitGraphRow: { props: ['commit', 'selected'], template: '<div :data-rendered-sha="commit.sha" :data-selected="selected">{{ commit.summary }}</div>' },
    } },
  })
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  expect(wrapper.get('[data-index-row="0"]').text()).toContain(commitAt(0).summary)
  const provisionalRows = wrapper.findAll('[data-index-row]')
  expect(provisionalRows.length).toBeGreaterThan(0)
  expect(provisionalRows.length).toBeLessThanOrEqual(38)
  await vi.advanceTimersByTimeAsync(120)
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  expect(commands.getCommitPosition).not.toHaveBeenCalled()
  await wrapper.setProps({ selectedSha: target.sha, revealTarget: { kind: 'commit', sha: target.sha } })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
  expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'million', target.sha)
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  const scroll = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]').element.scrollTop
  expect(scroll).toBeGreaterThan(0)
  expect(logicalScroll(scroll, TOTAL, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(OLD_POSITION - 1)
  expect(wrapper.get(`[data-rendered-sha="${target.sha}"]`).attributes('data-selected')).toBe('true')
  expect(wrapper.get(`[data-index-row="${OLD_POSITION}"]`).text()).toContain(target.summary)
  const hydrated = wrapper.emitted('hydrate') ?? []
  expect(hydrated.length).toBeGreaterThan(0)
  expect(hydrated.some(([node]) => (node as CommitNode).sha === target.sha)).toBe(true)
  expect(commands.getCommitRange.mock.calls.some(([, , start, count]) => start <= OLD_POSITION && start + count > OLD_POSITION)).toBe(true)
  expect(commands.getCommitRange.mock.calls.every(([, , , count]) => count <= 1024)).toBe(true)
})

it('shows the known full track before ingestion and hydrates a scrubbed skeleton without another scroll', async () => {
  let indexedCount = 0
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'growing', indexedCount, totalCount: TOTAL, isComplete: false } })
  commands.getCommitIndexProgress.mockImplementation(async () => ({ status: 'ok', data: { snapshot: 'growing', indexedCount, totalCount: TOTAL, isComplete: false } }))
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: {
    snapshot, start, nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'tab-growing', seedFilter: null,
      commits: [commitAt(0)], refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true, GcCommitGraphList: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div :data-rendered-sha="commit.sha">{{ commit.summary }}</div>' },
    } },
  })
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  expect(wrapper.get('[data-index-row="0"]').text()).toContain(commitAt(0).summary)
  expect(wrapper.findAll('[data-index-row]')).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(80)
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  expect(wrapper.get('[data-index-row="0"]').text()).toContain(commitAt(0).summary)
  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  surface.element.scrollTop = physicalScroll(OLD_POSITION * INDEX_ROW_HEIGHT, TOTAL, 560)
  await surface.trigger('scroll')
  await vi.advanceTimersByTimeAsync(80)
  const priorScroll = surface.element.scrollTop
  expect(wrapper.get(`[data-index-row="${OLD_POSITION}"]`).attributes('aria-label')).toBe('Loading commit')
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(commands.getCommitRange).not.toHaveBeenCalled()
  indexedCount = OLD_POSITION + 100
  await vi.advanceTimersByTimeAsync(220)
  expect(commands.getCommitIndexProgress).toHaveBeenCalledTimes(1)
  expect(wrapper.get(`[data-index-row="${OLD_POSITION}"]`).text()).toContain(commitAt(OLD_POSITION).summary)
  expect(surface.element.scrollTop).toBe(priorScroll)
  expect(logicalScroll(surface.element.scrollTop, TOTAL, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(OLD_POSITION)
  const calls = commands.getCommitRange.mock.calls
  expect(calls.length).toBeGreaterThan(0)
  expect(calls.every(([, , start, count]) => start + count <= indexedCount && count <= 1024)).toBe(true)
})

it('lays out only provisional viewport rows while the durable index status is pending', async () => {
  let resolveStatus: (value: unknown) => void = () => { throw new Error('status request did not start') }
  commands.getCommitIndexStatus.mockReturnValue(new Promise(resolve => { resolveStatus = resolve }))
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: {
    snapshot, start, nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
  } }))
  const layout = vi.spyOn(graphLayout, 'computeCommitGraphLayout')
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'provisional', seedFilter: null,
      commits: Array.from({ length: 5000 }, (_, index) => commitAt(index)),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], emits: ['select'], template: '<button :data-rendered-sha="commit.sha" @click="$emit(\'select\')">{{ commit.summary }}</button>' },
    } },
  })
  await nextTick()
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  expect(wrapper.get('[data-index-row="0"]').text()).toContain(commitAt(0).summary)
  const mounted = wrapper.findAll('[data-index-row]')
  expect(mounted.length).toBeGreaterThan(0)
  expect(mounted.length).toBeLessThanOrEqual(38)
  expect(layout.mock.calls.length).toBeGreaterThan(0)
  expect(layout.mock.calls.every(([commits]) => commits.length <= 38)).toBe(true)
  await wrapper.get('[data-index-row="0"]').trigger('click')
  expect(wrapper.emitted('select')).toEqual([[commitAt(0).sha]])
  expect(wrapper.emitted('hydrate')).toEqual([[commitAt(0)]])
  resolveStatus({ status: 'ok', data: { snapshot: 'ready', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  await vi.advanceTimersByTimeAsync(120)
  expect(commands.getCommitRange.mock.calls.length).toBeGreaterThan(0)
  expect(wrapper.get('[data-index-row="0"]').text()).toContain(commitAt(0).summary)
  expect(wrapper.findAll('[data-index-row]')).toHaveLength(mounted.length)
  expect(layout.mock.calls.every(([commits]) => commits.length <= 38)).toBe(true)
})

it('reveals an offscreen provisional SHA with worktree offsets and hands off to durable position lookup', async () => {
  let resolveStatus: (value: unknown) => void = () => { throw new Error('status did not start') }
  commands.getCommitIndexStatus.mockReturnValue(new Promise(resolve => { resolveStatus = resolve }))
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: 4000 })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: {
    snapshot, start, nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
  } }))
  const worktrees = [
    { path: '/repo', headOid: commitAt(0).sha, branchName: 'main', changeCount: 1, isCurrent: true },
    { path: '/worker', headOid: commitAt(3).sha, branchName: 'topic', changeCount: 2, isCurrent: false },
  ]
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'provisional-worktrees', seedFilter: null,
      commits: Array.from({ length: 5000 }, (_, index) => commitAt(index)),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees, selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div :data-rendered-sha="commit.sha">{{ commit.summary }}</div>' },
    } },
  })
  await nextTick()
  const worktreeRows = wrapper.findAll('[data-uncommitted-row]')
  expect(worktreeRows).toHaveLength(worktrees.length)
  expect(worktreeRows.length).toBeGreaterThan(0)
  expect(wrapper.get('[data-index-row="2"]').text()).toContain(commitAt(0).summary)
  await wrapper.get('[data-index-row="1"]').trigger('click')
  expect(wrapper.emitted('inspectWorktree')).toEqual([['/worker']])
  await wrapper.setProps({ selectedSha: commitAt(4000).sha, revealTarget: { kind: 'commit', sha: commitAt(4000).sha } })
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(commands.getCommitPosition).not.toHaveBeenCalled()
  expect(wrapper.get('[data-index-row="4002"]').text()).toContain(commitAt(4000).summary)
  expect(wrapper.findComponent(GcCommitGraphList).exists()).toBe(false)
  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  expect(logicalScroll(surface.element.scrollTop, 5002, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(4001)
  surface.element.scrollTop = physicalScroll(500 * INDEX_ROW_HEIGHT, 5002, 560)
  await surface.trigger('scroll')
  const manualScroll = surface.element.scrollTop
  expect(wrapper.get('[data-index-row="502"]').text()).toContain(commitAt(500).summary)
  await wrapper.setProps({ commits: [...wrapper.props('commits')], worktrees: [...worktrees] })
  expect(surface.element.scrollTop).toBe(manualScroll)
  expect(wrapper.get('[data-index-row="502"]').text()).toContain(commitAt(500).summary)
  expect(wrapper.find('[data-index-row="4002"]').exists()).toBe(false)
  resolveStatus({ status: 'ok', data: { snapshot: 'durable', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'durable', commitAt(4000).sha)
  expect(wrapper.get('[data-index-row="4002"]').text()).toContain(commitAt(4000).summary)
  expect(logicalScroll(surface.element.scrollTop, TOTAL + worktrees.length, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(4001)
  const hydrated = wrapper.emitted('hydrate') ?? []
  expect(hydrated.length).toBeGreaterThan(0)
  expect(hydrated.some(([node]) => (node as CommitNode).sha === commitAt(4000).sha)).toBe(true)
})

it('retains the revealed old tag across diff-pane resize and anchors later deliberate scrolling', async () => {
  const population = 1_186_094
  const position = 1_186_060
  const target = commitAt(position)
  const observers = new Map<Element, () => void>()
  vi.stubGlobal('ResizeObserver', class {
    constructor(private callback: ResizeObserverCallback) {}
    observe(element: Element) { observers.set(element, () => this.callback([], this as unknown as ResizeObserver)) }
    disconnect() { observers.clear() }
    unobserve(element: Element) { observers.delete(element) }
  })
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { snapshot: 'large-complete', indexedCount: population, totalCount: population, isComplete: true } })
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: position })
  commands.getCommitRange.mockImplementation(async (_path, snapshot, start, count) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: population, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
  } }))
  const worktrees = [{ path: '/repo', headOid: commitAt(0).sha, branchName: 'main', changeCount: 1, isCurrent: true }]
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'resized-tag', seedFilter: null,
      commits: [commitAt(0)], refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees, selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit', 'selected'], template: '<div :data-rendered-sha="commit.sha" :data-selected="selected">{{ commit.summary }}</div>' },
    } },
  })
  await vi.advanceTimersByTimeAsync(120)
  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  let height = 560
  Object.defineProperty(surface.element, 'clientHeight', { configurable: true, get: () => height })
  const resize = observers.get(surface.element)
  expect(observers.size).toBeGreaterThan(0)
  expect(resize).toBeTypeOf('function')
  if (resize === undefined) throw new Error('Missing history ResizeObserver')
  resize()
  await wrapper.setProps({ selectedSha: target.sha, revealTarget: { kind: 'commit', sha: target.sha } })
  await vi.advanceTimersByTimeAsync(160)
  const count = population + worktrees.length
  const anchor = logicalScroll(surface.element.scrollTop, count, height)
  expect(anchor / INDEX_ROW_HEIGHT).toBeCloseTo(position)
  expect(wrapper.get(`[data-rendered-sha="${target.sha}"]`).attributes('data-selected')).toBe('true')
  const before = surface.element.scrollTop
  height = 231
  resize()
  await vi.advanceTimersByTimeAsync(160)
  expect(surface.element.scrollTop).not.toBe(before)
  expect(logicalScroll(surface.element.scrollTop, count, height)).toBeCloseTo(anchor)
  const selected = wrapper.get<HTMLElement>(`[data-index-row="${position + 1}"]`)
  expect(selected.text()).toContain(target.summary)
  expect(selected.attributes('data-selected')).toBe('true')
  const selectedTop = Number.parseFloat(selected.element.style.top) - surface.element.scrollTop
  expect(selectedTop).toBeGreaterThanOrEqual(0)
  expect(selectedTop + INDEX_ROW_HEIGHT).toBeLessThanOrEqual(height)
  height = 0
  resize()
  await nextTick()
  expect(logicalScroll(surface.element.scrollTop, count, 560)).toBeCloseTo(anchor)
  height = 231
  resize()
  await vi.advanceTimersByTimeAsync(160)
  expect(logicalScroll(surface.element.scrollTop, count, height)).toBeCloseTo(anchor)
  expect(wrapper.get(`[data-rendered-sha="${target.sha}"]`).attributes('data-selected')).toBe('true')
  const manual = 500_000 * INDEX_ROW_HEIGHT + 7
  surface.element.scrollTop = physicalScroll(manual, count, height)
  await surface.trigger('scroll')
  await vi.advanceTimersByTimeAsync(160)
  expect(wrapper.get('[data-index-row="500001"]').text()).toContain(commitAt(500_000).summary)
  expect(wrapper.find(`[data-index-row="${position + 1}"]`).exists()).toBe(false)
  height = 430
  resize()
  await wrapper.setProps({ commits: [...wrapper.props('commits')], worktrees: [...worktrees] })
  await vi.advanceTimersByTimeAsync(160)
  expect(logicalScroll(surface.element.scrollTop, count, height)).toBeCloseTo(manual)
  expect(wrapper.get('[data-index-row="500001"]').text()).toContain(commitAt(500_000).summary)
  expect(wrapper.find(`[data-index-row="${position + 1}"]`).exists()).toBe(false)
  expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
  expect(commands.getCommitRange.mock.calls.length).toBeGreaterThan(0)
  expect(commands.getCommitRange.mock.calls.every(([, , , requested]) => requested <= 1024)).toBe(true)
})

it('inspects a focused WIP exactly once for Enter or Space and isolates its inline Open action', async () => {
  commands.getCommitIndexStatus.mockImplementation(() => new Promise(() => {}))
  const worktrees = [{ path: '/worker', headOid: childCommit.sha, branchName: 'topic', changeCount: 1, isCurrent: false }]
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: { repositoryKey: '/repo', contextKey: 'keyboard', seedFilter: null, commits: [childCommit], refsBySha: new Map(), selectedSha: null, now: 0, widths: GRAPH_COLUMN_DEFAULTS, worktrees, selectedWorktree: null, worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null },
    global: { plugins: [createPinia()] },
  })
  const row = wrapper.get<HTMLElement>('[data-uncommitted-row]')
  row.element.focus()
  expect(document.activeElement).toBe(row.element)
  await row.trigger('keydown', { key: 'Enter' })
  expect(wrapper.emitted('inspectWorktree')).toEqual([['/worker']])
  await row.trigger('keydown', { key: ' ' })
  expect(wrapper.emitted('inspectWorktree')).toEqual([['/worker'], ['/worker']])
  const open = row.get<HTMLElement>('[data-open-worktree]')
  open.element.focus()
  await open.trigger('keydown', { key: 'Enter' })
  await open.trigger('click')
  expect(wrapper.emitted('inspectWorktree')).toHaveLength(2)
  expect(wrapper.emitted('openWorktree')).toEqual([[{ path: '/worker', contextKey: 'keyboard', repositoryKey: '/repo' }]])
})


it('bounds provisional seed reads before layout and preserves scrolled absolute positions', async () => {
  commands.getCommitIndexStatus.mockImplementation(() => new Promise(() => {}))
  const sourceCount = 200_000
  let reads = new Set<number>()
  const commits = markRaw(new Proxy(Array.from({ length: sourceCount }, (_, index) => commitAt(index)), {
    get(target, key, receiver) {
      if (typeof key === 'string' && /^\d+$/.test(key)) reads.add(Number(key))
      return Reflect.get(target, key, receiver)
    },
  }))
  const wrapper = mount({ render: () => h(GcIndexedCommitGraph, { repositoryKey: '/repo', contextKey: 'bounded-seed', seedFilter: null, commits, refsBySha: new Map(), selectedSha: null, now: 0, widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null, worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null }) }, {
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  expect(reads.size).toBeGreaterThan(0)
  expect(reads.size).toBeLessThanOrEqual(GRAPH_HOVER_NODE_LIMIT)
  reads = new Set()
  const position = 100_000
  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  surface.element.scrollTop = physicalScroll(position * INDEX_ROW_HEIGHT, sourceCount, 560)
  await surface.trigger('scroll')
  expect(reads.size).toBeGreaterThan(0)
  expect(reads.size).toBeLessThanOrEqual(GRAPH_HOVER_NODE_LIMIT)
  expect(Math.min(...reads)).toBeGreaterThan(position - GRAPH_HOVER_NODE_LIMIT)
  expect(wrapper.get(`[data-index-row="${position}"]`).text()).toContain(commitAt(position).summary)
})

it('emits bounded railWidth of 144px with 18 WIP rows and aligns message boundary, shrinking without stale min', async () => {
  const commits = [commitAt(0)]
  const worktrees = Array.from({ length: 18 }, (_, index) => ({
    path: `/work/${index}`,
    headOid: commits[0]!.sha,
    branchName: `feature-${index}`,
    changeCount: index + 1,
    isCurrent: index === 0,
  }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'wip-18', seedFilter: null,
      commits, refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees, selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  const emitted = wrapper.emitted('railWidth')
  expect(emitted).toBeDefined()
  expect(emitted?.at(-1)).toEqual([144])

  const uncommittedRows = wrapper.findAll('[data-uncommitted-row]')
  expect(uncommittedRows.length).toBe(worktrees.length)
  for (const row of uncommittedRows) {
    const style = (row.element as HTMLElement).style.gridTemplateColumns
    expect(style.startsWith('160px 144px')).toBe(true)
  }

  await wrapper.setProps({ worktrees: [] })
  expect(wrapper.emitted('railWidth')?.at(-1)).toEqual([80])
})
