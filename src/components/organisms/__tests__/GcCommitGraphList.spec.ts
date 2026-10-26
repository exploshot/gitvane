import { enableAutoUnmount, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import { createPinia, setActivePinia } from 'pinia'

import { GRAPH_HOVER_DELAY_MS, GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import { useMessagesStore } from '@/stores/messages'
import { COMMIT_ROW_SELECT_ATTRIBUTE } from '@/constants/graphRefMenu'
import { COMMIT_HOVER } from '@/constants/commitHover'
import { GRAPH_COLUMN_IDS } from '@/constants/graphWorkspace'
import GcCommitGraphCanvas from '@/components/molecules/GcCommitGraphCanvas.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcCommitGraphRow from '@/components/organisms/GcCommitGraphRow.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import { COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_GRAPH_MAX_RAIL_WIDTH_PX, COMMIT_GRAPH_NAVIGATION_KEYS, COMMIT_GRAPH_RAIL_WIDTH_PX, COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE, COMMIT_GRAPH_VISIBLE_LANE_LIMIT, COMMIT_GRAPH_OVERFLOW_COPY, COMMIT_GRAPH_OVERSCAN_ROWS, COMMIT_ROW_HEIGHT_PX, renderedGraphLaneCount } from '@/constants/graph'
import type { BranchRef, CommitNode, GraphLayoutRow } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)

const RESIZE_FRAME_FLUSH_MS = 20
const VIEWPORT_HEIGHT_PX = 280
const FIXTURE_SIZE = 100
const FORMER_LANE_LIMIT = 24
const FIXTURE_NOW_MS = 1_700_000_000_000
const observers: RecordingResizeObserver[] = []

class RecordingResizeObserver {
  observe = vi.fn()
  unobserve = vi.fn()
  disconnect = vi.fn()

  constructor(readonly callback: ResizeObserverCallback) {
    observers.push(this)
  }

  resize(target: Element, height: number): void {
    const entry = { target, contentRect: new DOMRect(0, 0, 0, height) } as ResizeObserverEntry
    this.callback([entry], this)
  }

  empty(): void {
    this.callback([], this)
  }
}

beforeEach(() => {
  setActivePinia(createPinia())
  observers.length = 0
  vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(VIEWPORT_HEIGHT_PX)
  vi.stubGlobal('ResizeObserver', RecordingResizeObserver)
})

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

function makeCommit(index: number): CommitNode {
  return {
    sha: index.toString(16).padStart(40, '0'),
    parents: [],
    author: { name: 'DOM Test Author', email: 'dom@example.com', timestamp: 0, offsetMinutes: 0 },
    committer: { name: 'DOM Test Author', email: 'dom@example.com', timestamp: 0, offsetMinutes: 0 },
    summary: `Commit ${index}`,
    body: null,
  }
}

function makeBranch(name: string, targetSha: string): BranchRef {
  return {
    name,
    fullName: `refs/heads/${name}`,
    kind: 'localBranch',
    remoteName: null,
    targetSha,
    isHead: false,
    upstream: null,
    ahead: 0,
    behind: 0,
  }
}

function fixtureLayout(commits: readonly CommitNode[]): GraphLayoutRow[] {
  const positions = new Map(commits.map((commit, row) => [commit.sha, row]))
  const mergeParents = commits[0]?.parents ?? []
  const lanes = new Map(mergeParents.map((parent, index) => [parent, index]))
  return commits.map((commit, row) => ({ sha: commit.sha, row, lane: lanes.get(commit.sha) ?? 0,
    edges: commit.parents.flatMap(parentSha => {
      const parentRow = positions.get(parentSha)
      return parentRow === undefined ? [] : [{ parentSha, parentRow, parentLane: lanes.get(parentSha) ?? 0 }]
    }) }))
}

function mountList(commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index)), refsBySha = new Map<string, BranchRef[]>(), attach = false) {
  const pinia = createPinia()
  setActivePinia(pinia)
  return mount(GcCommitGraphList, {
    props: { commits, layout: fixtureLayout(commits), refsBySha, selectedSha: null, now: FIXTURE_NOW_MS },
    global: { plugins: [pinia], stubs: { GcCommitGraphCanvas: true } },
    ...(attach ? { attachTo: document.body } : {}),
  })
}

function focusedRowIndex(): string | null {
  return document.activeElement?.getAttribute(COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE) ?? null
}

function renderedIndices(wrapper: ReturnType<typeof mountList>): number[] {
  return wrapper.findAllComponents(GcCommitGraphRow).map((row: VueWrapper<InstanceType<typeof GcCommitGraphRow>>) =>
    wrapper.props('commits').findIndex((commit: CommitNode) => commit.sha === row.props('commit').sha),
  )
}

function expectCoverage(wrapper: ReturnType<typeof mountList>, top: number, height: number): void {
  const rendered = renderedIndices(wrapper)
  const intersecting = wrapper.props('commits').flatMap((_: CommitNode, index: number) =>
    index * COMMIT_ROW_HEIGHT_PX < top + height && (index + 1) * COMMIT_ROW_HEIGHT_PX > top ? [index] : [],
  )
  expect(intersecting.length).toBeGreaterThan(0)
  expect(rendered.length).toBeGreaterThanOrEqual(intersecting.length)
  for (const index of intersecting) expect(rendered).toContain(index)
}

describe('GcCommitGraphList', () => {
  it('keeps newly prepended commits visible while the list is pinned to the first row', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const wrapper = mountList(commits)
    wrapper.element.scrollTop = COMMIT_ROW_HEIGHT_PX - 1
    await wrapper.trigger('scroll')
    const updated = [makeCommit(FIXTURE_SIZE), ...commits]
    await wrapper.setProps({ commits: updated, layout: fixtureLayout(updated) })
    await nextTick()
    expect(wrapper.element.scrollTop).toBe(0)
    expect(renderedIndices(wrapper)).toContain(0)
  })

  it('marks every selected commit as pressed when more than two commits are selected', async () => {
    const commits = [makeCommit(0), makeCommit(1), makeCommit(2)]
    const wrapper = mountList(commits)
    await wrapper.setProps({ selectedSha: commits[0]!.sha, selectionShas: new Set(commits.map(commit => commit.sha)) })
    const rows = wrapper.findAllComponents(GcCommitGraphRow)
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.map(row => row.props('commit').sha)).toEqual(commits.map(commit => commit.sha))
    for (const row of rows) {
      expect(row.props('selected')).toBe(true)
      expect(row.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`).attributes('aria-pressed')).toBe('true')
    }
  })

  it('keeps searching older pages and only reports no matches after the snapshot is complete', async () => {
    const first = [makeCommit(0)]
    const wrapper = mountList(first)
    await wrapper.setProps({ query: 'older subject', canLoadMore: true, searchComplete: false })
    expect(wrapper.emitted('loadMore')).toHaveLength(1)
    expect(useMessagesStore().items.some(item => item.text === GRAPH_WORKSPACE_COPY.searchIncomplete)).toBe(true)
    expect(wrapper.text()).not.toContain('No commits or worktrees match')

    await wrapper.setProps({ loadingMore: true })
    const second = [...first, makeCommit(1)]
    await wrapper.setProps({ commits: second, layout: fixtureLayout(second) })
    expect(wrapper.emitted('loadMore')).toHaveLength(1)
    await wrapper.setProps({ loadingMore: false })
    expect(wrapper.emitted('loadMore')).toHaveLength(2)

    const older = { ...makeCommit(2), summary: 'Older subject' }
    const all = [...second, older]
    await wrapper.setProps({ loadingMore: true, commits: all, layout: fixtureLayout(all) })
    await wrapper.setProps({ loadingMore: false, canLoadMore: false, searchComplete: true })
    expect(wrapper.emitted('loadMore')).toHaveLength(2)
    expect(wrapper.findAllComponents(GcCommitGraphRow).map(row => row.props('commit').sha)).toEqual([older.sha])
    expect(wrapper.text()).not.toContain(GRAPH_WORKSPACE_COPY.searchIncomplete)
    expect(wrapper.text()).not.toContain('No commits or worktrees match')

    await wrapper.setProps({ query: 'missing subject' })
    expect(wrapper.text()).toContain('No commits or worktrees match')
  })

  it('keeps partial results visible when the history snapshot ends at its limit', async () => {
    const wrapper = mountList([makeCommit(0)])
    await wrapper.setProps({ query: 'missing subject', canLoadMore: false, searchComplete: false })
    expect(useMessagesStore().items.some(item => item.text === GRAPH_WORKSPACE_COPY.searchIncomplete)).toBe(true)
    expect(wrapper.text()).not.toContain('No commits or worktrees match')
  })

  it('does not publish an incomplete search warning when an existing query survives a history refresh', async () => {
    const wrapper = mountList([makeCommit(0)])
    const messages = useMessagesStore()
    const addMessage = vi.spyOn(messages, 'add')
    await wrapper.setProps({ query: 'current session', searchComplete: true })
    expect(addMessage).not.toHaveBeenCalled()

    await wrapper.setProps({ searchComplete: false, loadingMore: true })
    expect(addMessage).not.toHaveBeenCalled()
    await wrapper.setProps({ loadingMore: false, searchComplete: true })
    expect(addMessage).not.toHaveBeenCalled()

    await wrapper.setProps({ searchComplete: false, query: 'another search' })
    expect(addMessage).toHaveBeenCalledOnce()
    expect(messages.items).toEqual([expect.objectContaining({ text: GRAPH_WORKSPACE_COPY.searchIncomplete })])
  })

  it('makes commit rows draggable only while Ctrl is held and clears the state on blur', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const wrapper = mountList(commits)
    expect(commits.length).toBeGreaterThan(0)
    const rows = wrapper.findAll('[data-commit-row]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.every(row => row.attributes('draggable') === 'false')).toBe(true)
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Control', ctrlKey: true }))
    await nextTick()
    expect(rows.every(row => row.attributes('draggable') === 'true')).toBe(true)
    window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Control' }))
    await nextTick()
    expect(rows.every(row => row.attributes('draggable') === 'false')).toBe(true)
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Control', ctrlKey: true }))
    await nextTick()
    window.dispatchEvent(new Event('blur'))
    await nextTick()
    expect(rows.every(row => row.attributes('draggable') === 'false')).toBe(true)
  })

  it('starts only a Ctrl drag and emits a drop on an unpublished commit', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const wrapper = mountList(commits)
    await wrapper.setProps({ reorderableShas: new Set(commits.map(commit => commit.sha)), reorderReason: null })
    expect(commits.length).toBeGreaterThan(0)
    const source = wrapper.get('[data-commit-sha="' + commits[0]!.sha + '"]').element
    const transfer = { setData: vi.fn(), effectAllowed: '', dropEffect: '' }
    const fire = (target: Element, type: string, values: Record<string, unknown>) => {
      const event = new Event(type, { bubbles: true, cancelable: true })
      Object.assign(event, { dataTransfer: transfer, ...values })
      target.dispatchEvent(event)
      return event
    }
    expect(fire(source, 'dragstart', { ctrlKey: false }).defaultPrevented).toBe(true)
    expect(wrapper.find('[data-reorder-status]').exists()).toBe(false)
    fire(source, 'dragstart', { ctrlKey: true })
    await nextTick()
    expect(wrapper.get('[data-reorder-status]').text()).toContain('Drop to reorder commits')
    fire(wrapper.element, 'dragover', { clientY: 2 * COMMIT_ROW_HEIGHT_PX + 1, ctrlKey: true })
    await nextTick()
    expect(wrapper.findAll('[data-reorder-indicator]')).toHaveLength(1)
    fire(wrapper.element, 'drop', { clientY: 2 * COMMIT_ROW_HEIGHT_PX + 1, ctrlKey: true })
    expect(wrapper.emitted('reorder')).toEqual([[{ sourceSha: commits[0]!.sha, targetSha: commits[2]!.sha, before: true }]])
    fire(source, 'dragstart', { ctrlKey: true })
    fire(wrapper.element, 'dragover', { clientY: 2 * COMMIT_ROW_HEIGHT_PX + 1, ctrlKey: false })
    await nextTick()
    expect(wrapper.get('[data-reorder-status]').text()).not.toContain('Hold Ctrl')
    fire(wrapper.element, 'drop', { clientY: 2 * COMMIT_ROW_HEIGHT_PX + 1, ctrlKey: false })
    expect(wrapper.emitted('reorder')).toHaveLength(1)
    await wrapper.setProps({ reorderableShas: new Set(commits.slice(1).map(commit => commit.sha)) })
    fire(source, 'dragstart', { ctrlKey: true })
    fire(wrapper.element, 'dragover', { clientY: 2 * COMMIT_ROW_HEIGHT_PX + 1, ctrlKey: true })
    await nextTick()
    expect(wrapper.get('[data-reorder-status]').text()).not.toContain('Only commits above the upstream boundary')
    expect(wrapper.get('[data-reorder-indicator]').classes()).toContain('border-red')
    fire(wrapper.element, 'drop', { clientY: 2 * COMMIT_ROW_HEIGHT_PX + 1, ctrlKey: true })
    expect(wrapper.emitted('reorder')).toHaveLength(1)
  })
  it('cancels a Ctrl drag on Escape and dragend without a drop', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const wrapper = mountList(commits)
    await wrapper.setProps({ reorderableShas: new Set(commits.map(commit => commit.sha)), reorderReason: null })
    expect(commits.length).toBeGreaterThan(0)
    const source = wrapper.get(`[data-commit-sha="${commits[0]!.sha}"]`).element
    const transfer = { setData: vi.fn(), effectAllowed: '', dropEffect: '' }
    const fire = (target: EventTarget, type: string, values: Record<string, unknown>) => {
      const event = new Event(type, { bubbles: true, cancelable: true })
      Object.assign(event, { dataTransfer: transfer, ...values })
      target.dispatchEvent(event)
    }
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Control', ctrlKey: true }))
    await nextTick()
    expect(source.getAttribute('draggable')).toBe('true')
    fire(source, 'dragstart', { ctrlKey: true })
    fire(wrapper.element, 'dragover', { clientY: 2 * COMMIT_ROW_HEIGHT_PX + 1, ctrlKey: true })
    await nextTick()
    expect(wrapper.findAll('[data-reorder-indicator]')).toHaveLength(1)
    window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Control' }))
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    fire(window, 'dragend', {})
    await nextTick()
    expect(source.getAttribute('draggable')).toBe('false')
    expect(wrapper.find('[data-reorder-status]').exists()).toBe(false)
    expect(wrapper.find('[data-reorder-indicator]').exists()).toBe(false)
    fire(wrapper.element, 'drop', { clientY: 2 * COMMIT_ROW_HEIGHT_PX + 1, ctrlKey: false })
    expect(wrapper.emitted('reorder')).toBeUndefined()
  })
  it('reveals an unmounted commit and repeats the jump without passive refresh scroll', async () => {
    const wrapper = mountList()
    await nextTick()
    const target = { kind: 'commit' as const, sha: makeCommit(80).sha }
    expect(renderedIndices(wrapper)).not.toContain(80)
    await wrapper.setProps({ revealTarget: target, selectedSha: target.sha })
    const expectedTop = 79 * COMMIT_ROW_HEIGHT_PX
    expect(wrapper.element.scrollTop).toBe(expectedTop)
    expect(renderedIndices(wrapper)).toContain(80)
    wrapper.element.scrollTop = 0
    await wrapper.trigger('scroll')
    await wrapper.setProps({ commits: [...wrapper.props('commits')] })
    expect(wrapper.element.scrollTop).toBe(0)
    expect(renderedIndices(wrapper)).not.toContain(80)
    await wrapper.setProps({ revealTarget: { ...target } })
    expect(wrapper.element.scrollTop).toBe(expectedTop)
    expect(renderedIndices(wrapper)).toContain(80)
  })

  it('reveals the exact dirty worktree among siblings and a clean worktree HEAD', async () => {
    const wrapper = mountList()
    const trees = [
      { path: '/first', headOid: makeCommit(80).sha, branchName: 'first', changeCount: 2, isCurrent: false },
      { path: '/second', headOid: makeCommit(80).sha, branchName: 'second', changeCount: 3, isCurrent: false },
      { path: '/clean', headOid: makeCommit(50).sha, branchName: 'clean', changeCount: 0, isCurrent: false },
    ]
    await wrapper.setProps({ worktrees: trees, selectedWorktree: '/second', revealTarget: { kind: 'worktree', path: '/second' } })
    expect(wrapper.element.scrollTop).toBe(80 * COMMIT_ROW_HEIGHT_PX)
    const selected = wrapper.findAllComponents(GcUncommittedRow).filter(row => row.props('selected'))
    expect(selected).toHaveLength(1)
    expect(selected[0]!.props('path')).toBe('/second')
    await wrapper.setProps({ selectedWorktree: '/clean', revealTarget: { kind: 'worktree', path: '/clean' } })
    expect(wrapper.element.scrollTop).toBe(49 * COMMIT_ROW_HEIGHT_PX)
    expect(wrapper.findAllComponents(GcCommitGraphRow).filter(row => row.props('selected')).map(row => row.props('commit').sha)).toEqual([makeCommit(50).sha])
  })

  it('waits for a hidden History viewport and reveals after the filter is cleared', async () => {
    vi.useFakeTimers()
    const wrapper = mountList()
    await nextTick()
    observers[0]!.resize(wrapper.element, 0)
    await vi.advanceTimersByTimeAsync(RESIZE_FRAME_FLUSH_MS)
    await wrapper.setProps({ query: 'absent', revealTarget: { kind: 'commit', sha: makeCommit(80).sha } })
    expect(useMessagesStore().items.some(item => item.text === GRAPH_WORKSPACE_COPY.revealUnavailable)).toBe(true)
    await wrapper.setProps({ query: '' })
    expect(wrapper.element.scrollTop).toBe(0)
    observers[0]!.resize(wrapper.element, VIEWPORT_HEIGHT_PX)
    await vi.advanceTimersByTimeAsync(RESIZE_FRAME_FLUSH_MS)
    expect(wrapper.element.scrollTop).toBe(79 * COMMIT_ROW_HEIGHT_PX)
    expect(renderedIndices(wrapper)).toContain(80)
    expect(wrapper.text()).not.toContain(GRAPH_WORKSPACE_COPY.revealUnavailable)
  })

  it('reports an unloaded target without jumping to an unrelated commit', async () => {
    const wrapper = mountList()
    await nextTick()
    wrapper.element.scrollTop = 10 * COMMIT_ROW_HEIGHT_PX
    await wrapper.trigger('scroll')
    await wrapper.setProps({ revealTarget: { kind: 'commit', sha: makeCommit(500).sha } })
    expect(wrapper.element.scrollTop).toBe(10 * COMMIT_ROW_HEIGHT_PX)
    expect(useMessagesStore().items.some(item => item.text === GRAPH_WORKSPACE_COPY.revealUnavailable)).toBe(true)
    await wrapper.setProps({ revealTarget: null })
    expect(wrapper.text()).not.toContain(GRAPH_WORKSPACE_COPY.revealUnavailable)
  })

  it('retains admitted row arrays while scrolling within the same row window', async () => {
    const wrapper = mountList()
    await nextTick()
    wrapper.element.scrollTop = 20 * COMMIT_ROW_HEIGHT_PX
    await wrapper.trigger('scroll')
    const canvas = wrapper.getComponent(GcCommitGraphCanvas)
    const visible = canvas.props('rows')
    const edges = canvas.props('edgeRows')
    expect(visible.length).toBeGreaterThan(0)
    wrapper.element.scrollTop += 1
    await wrapper.trigger('scroll')
    expect(canvas.props('rows')).toBe(visible)
    expect(canvas.props('edgeRows')).toBe(edges)
    wrapper.element.scrollTop += COMMIT_ROW_HEIGHT_PX
    await wrapper.trigger('scroll')
    expect(canvas.props('rows')).not.toBe(visible)
    wrapper.unmount()
  })

  it.each([1, 13, 27, 853])('covers every intersecting row and forward overscan at scrollTop %i', async (top) => {
    const wrapper = mountList()
    await nextTick()
    wrapper.element.scrollTop = top
    await wrapper.trigger('scroll')

    expectCoverage(wrapper, top, VIEWPORT_HEIGHT_PX)
    const rendered = renderedIndices(wrapper)
    expect(rendered.length).toBeLessThan(wrapper.props('commits').length)
    const viewportEnd = top + VIEWPORT_HEIGHT_PX
    const forwardRows = wrapper.props('commits').flatMap((_: CommitNode, index: number) =>
      index * COMMIT_ROW_HEIGHT_PX >= viewportEnd
        && index * COMMIT_ROW_HEIGHT_PX < viewportEnd + COMMIT_GRAPH_OVERSCAN_ROWS * COMMIT_ROW_HEIGHT_PX ? [index] : [],
    )
    expect(forwardRows.length).toBeGreaterThan(0)
    expect(forwardRows).toHaveLength(COMMIT_GRAPH_OVERSCAN_ROWS)
    for (const index of forwardRows) expect(rendered).toContain(index)
  })

  it('renders an empty graph with zero total height', async () => {
    const wrapper = mountList([])
    await nextTick()
    expect(wrapper.findAllComponents(GcCommitGraphRow)).toHaveLength(wrapper.props('commits').length)
    expect(wrapper.get('[data-ui="history-content"]').attributes('style')).toContain('height: 0px')
    expect(wrapper.getComponent(GcCommitGraphCanvas).props('rows')).toHaveLength(0)
  })

  it.each([1, 4])('renders every row of a short graph of %i commits', async (length) => {
    const commits = Array.from({ length }, (_, index) => makeCommit(index))
    const wrapper = mountList(commits)
    await nextTick()
    const indices = renderedIndices(wrapper)
    expect(indices).toHaveLength(commits.length)
    expect(indices.length).toBeGreaterThan(0)
    expect(indices).toEqual(commits.map((_, index) => index))
    expect(wrapper.get('[data-ui="history-content"]').attributes('style')).toContain(`height: ${commits.length * COMMIT_ROW_HEIGHT_PX}px`)
  })

  it('clamps the initial window at the first row and the last page at the final row', async () => {
    const wrapper = mountList()
    await nextTick()
    expectCoverage(wrapper, 0, VIEWPORT_HEIGHT_PX)
    expect(renderedIndices(wrapper)[0]).toBe(0)
    const top = wrapper.props('commits').length * COMMIT_ROW_HEIGHT_PX - VIEWPORT_HEIGHT_PX
    wrapper.element.scrollTop = top
    await wrapper.trigger('scroll')
    expectCoverage(wrapper, top, VIEWPORT_HEIGHT_PX)
    const indices = renderedIndices(wrapper)
    expect(indices.at(-1)).toBe(wrapper.props('commits').length - 1)
    expect(indices.length).toBeGreaterThan(0)
    for (const index of indices) expect(index).toBeLessThan(wrapper.props('commits').length)
  })

  it('updates viewport coverage on resize and ignores an empty observer delivery', async () => {
    vi.useFakeTimers()
    const wrapper = mountList()
    await nextTick()
    expect(observers).toHaveLength(1)
    const observer = observers[0]!
    expect(observer.observe).toHaveBeenCalledWith(wrapper.element)
    const before = renderedIndices(wrapper)
    expect(before.length).toBeGreaterThan(0)
    const height = VIEWPORT_HEIGHT_PX * 3
    observer.resize(wrapper.element, height)
    await vi.advanceTimersByTimeAsync(RESIZE_FRAME_FLUSH_MS)
    expectCoverage(wrapper, 0, height)
    const resized = renderedIndices(wrapper)
    expect(resized.length).toBeGreaterThan(before.length)
    observer.empty()
    await vi.advanceTimersByTimeAsync(RESIZE_FRAME_FLUSH_MS)
    expect(renderedIndices(wrapper)).toEqual(resized)
  })

  it('disconnects the previous observer on container replacement and the active observer on unmount', async () => {
    const wrapper = mountList()
    await nextTick()
    expect(observers).toHaveLength(1)
    const previous = observers[0]!
    const replacement = document.createElement('div')
    const instance = wrapper.vm as unknown as { containerRef: HTMLDivElement | null }
    instance.containerRef = replacement
    await nextTick()
    expect(previous.disconnect).toHaveBeenCalledTimes(1)
    expect(observers).toHaveLength(2)
    const current = observers[1]!
    expect(current.observe).toHaveBeenCalledWith(replacement)
    wrapper.unmount()
    expect(current.disconnect).toHaveBeenCalled()
  })

  it('renders supplied refs as chips and leaves unreferenced commits without chips', async () => {
    const commits = [makeCommit(0), makeCommit(1)]
    const names = ['main', 'release']
    const refs = names.map((name) => makeBranch(name, commits[0]!.sha))
    const wrapper = mountList(commits, new Map([[commits[0]!.sha, refs]]))
    await nextTick()
    const rows = wrapper.findAllComponents(GcCommitGraphRow)
    expect(rows).toHaveLength(commits.length)
    const chips = rows[0]!.findAllComponents(GcRefChip)
    expect(chips).toHaveLength(1)
    expect(chips.length).toBeGreaterThan(0)
    expect(chips.map((chip: VueWrapper<InstanceType<typeof GcRefChip>>) => chip.props('label'))).toEqual(names.slice(0, 1))
    expect(rows[0]!.get('[data-ref-column]').attributes('title')).toContain(names[1])
    expect(rows[1]!.props('refs')).toEqual([])
    expect(rows[1]!.findAllComponents(GcRefChip)).toHaveLength(0)
  })

  it('emits the clicked commit sha and marks the selected row', async () => {
    const commits = [makeCommit(0), makeCommit(1)]
    const wrapper = mountList(commits)
    await nextTick()
    const rows = wrapper.findAllComponents(GcCommitGraphRow)
    expect(rows).toHaveLength(commits.length)
    await rows[1]!.trigger('click')
    expect(wrapper.emitted('select')).toEqual([[commits[1]!.sha]])
    await wrapper.setProps({ selectedSha: commits[1]!.sha })
    expect(rows[0]!.attributes('data-selected')).toBe('false')
    expect(rows[1]!.attributes('data-selected')).toBe('true')
  })

  it('clamps a mounted scrolled list when commits shrink and preserves position on append', async () => {
    const wrapper = mountList()
    await nextTick()
    const top = VIEWPORT_HEIGHT_PX * 5
    wrapper.element.scrollTop = top
    await wrapper.trigger('scroll')
    expectCoverage(wrapper, top, VIEWPORT_HEIGHT_PX)
    const extended = [...wrapper.props('commits'), makeCommit(FIXTURE_SIZE)]
    await wrapper.setProps({ commits: extended, layout: fixtureLayout(extended) })
    expect(wrapper.element.scrollTop).toBe(top)
    expectCoverage(wrapper, top, VIEWPORT_HEIGHT_PX)
    const shorter = [makeCommit(0), makeCommit(1)]
    await wrapper.setProps({ commits: shorter, layout: fixtureLayout(shorter) })
    expect(wrapper.element.scrollTop).toBe(0)
    expect(renderedIndices(wrapper)).toHaveLength(shorter.length)
    expectCoverage(wrapper, 0, VIEWPORT_HEIGHT_PX)
  })

  it('passes edges whose child precedes the window while keeping node rows windowed', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    commits[0]!.parents = [commits.at(-1)!.sha]
    const wrapper = mountList(commits)
    await nextTick()
    wrapper.element.scrollTop = VIEWPORT_HEIGHT_PX * 4
    await wrapper.trigger('scroll')
    const canvas = wrapper.getComponent(GcCommitGraphCanvas)
    const rows = canvas.props('rows')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows[0]!.row).toBeGreaterThan(COMMIT_GRAPH_OVERSCAN_ROWS)
    const edgeRows = canvas.props('edgeRows')
    expect(edgeRows).toHaveLength(commits.filter((commit) => commit.parents.length > 0).length)
    expect(edgeRows.length).toBeGreaterThan(0)
    expect(edgeRows[0]!.sha).toBe(commits[0]!.sha)
    expect(edgeRows[0]!.row).toBeLessThan(canvas.props('rowOffset'))
  })

  it('caps the graph rail and keeps overflow nodes discoverable and selectable', async () => {
    const parents = Array.from({ length: FORMER_LANE_LIMIT + 2 }, (_, index) => makeCommit(index + 1))
    const merge = makeCommit(0)
    merge.parents = parents.map((parent) => parent.sha)
    const wrapper = mountList([merge, ...parents])
    await nextTick()
    const canvas = wrapper.getComponent(GcCommitGraphCanvas)
    expect(canvas.props('laneCount')).toBe(parents.length)
    expect(canvas.props('laneCount')).toBeGreaterThan(FORMER_LANE_LIMIT)
    const rows = wrapper.findAllComponents(GcCommitGraphRow)
    expect(rows.length).toBeGreaterThan(0)
    for (const row of rows) expect(row.props('widths')).toMatchObject({ graph: COMMIT_GRAPH_MAX_RAIL_WIDTH_PX })
    expect(wrapper.emitted('overflowLanes')?.at(-1)).toEqual([parents.length - COMMIT_GRAPH_VISIBLE_LANE_LIMIT])
    const overflowNodes = wrapper.findAll('[data-graph-overflow-node]')
    expect(overflowNodes.length).toBeGreaterThan(0)
    for (const node of overflowNodes) expect(node.attributes('tabindex')).toBe('-1')
    const overflowNode = wrapper.get('[data-graph-overflow-node]')
    const lane = Number(overflowNode.attributes('data-original-lane'))
    expect(lane).toBeGreaterThanOrEqual(COMMIT_GRAPH_VISIBLE_LANE_LIMIT)
    expect(overflowNode.attributes('aria-label')).toBe(COMMIT_GRAPH_OVERFLOW_COPY.lane(lane))
    const original = canvas.props('rows').find(row => row.lane === lane)
    expect(original).toBeDefined()
    await overflowNode.trigger('click')
    expect(wrapper.emitted('select')).toEqual([[original!.sha]])
  })
  it.each([3, COMMIT_GRAPH_VISIBLE_LANE_LIMIT, FORMER_LANE_LIMIT + 2])('emits a rail width driven by the actual lane count, keeping the header aligned (NGG-159, %i lanes)', async (parentCount) => {
    const parents = Array.from({ length: parentCount }, (_, index) => makeCommit(index + 1))
    const merge = makeCommit(0)
    merge.parents = parents.map((parent) => parent.sha)
    const wrapper = mountList([merge, ...parents])
    await nextTick()
    const canvas = wrapper.getComponent(GcCommitGraphCanvas)
    const laneCount = canvas.props('laneCount')
    expect(laneCount).toBe(parentCount)
    const expectedRailWidth = Math.max(COMMIT_GRAPH_RAIL_WIDTH_PX, renderedGraphLaneCount(laneCount) * COMMIT_GRAPH_LANE_WIDTH_PX)
    if (parentCount > COMMIT_GRAPH_VISIBLE_LANE_LIMIT) expect(expectedRailWidth).toBe(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)
    const emittedRailWidths = wrapper.emitted('railWidth')
    expect(emittedRailWidths).toBeDefined()
    expect(emittedRailWidths?.at(-1)).toEqual([expectedRailWidth])
    const rows = wrapper.findAllComponents(GcCommitGraphRow)
    expect(rows.length).toBeGreaterThan(0)
    for (const row of rows) expect(row.props('widths')?.graph).toBe(expectedRailWidth)
  })

  it('includes WIP in virtual heights and keeps its head connection when scrolling', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const worktrees = Array.from({ length: 40 }, (_, index) => ({ path: `/work/${index}`, headOid: commits[0]!.sha, branchName: `feature-${index}`, changeCount: index + 1, isCurrent: false }))
    const wrapper = mountList(commits)
    await wrapper.setProps({ worktrees })
    const population = commits.length + worktrees.length
    expect(population).toBeGreaterThan(FIXTURE_SIZE)
    expect(wrapper.get('[data-ui="history-content"]').attributes('style')).toContain(`height: ${population * COMMIT_ROW_HEIGHT_PX}px`)
    const top = COMMIT_ROW_HEIGHT_PX * 35
    wrapper.element.scrollTop = top
    await wrapper.trigger('scroll')
    const wip = wrapper.findAllComponents(GcUncommittedRow)
    expect(wip.length).toBeGreaterThan(0)
    expect(wip.length).toBeLessThan(worktrees.length)
    const canvas = wrapper.getComponent(GcCommitGraphCanvas)
    expect(canvas.props('rows').length).toBeLessThan(population)
    const edgeRows = canvas.props('edgeRows')
    expect(edgeRows.length).toBeGreaterThan(0)
    for (const row of edgeRows) expect(row.edges[0]!.parentRow).toBe(worktrees.length)
  })

  it('selects WIP through inspection without emitting a commit selection', async () => {
    const commits = [makeCommit(0)]
    const wrapper = mountList(commits)
    await wrapper.setProps({ worktrees: [{ path: '/work/feature', headOid: commits[0]!.sha, branchName: 'feature', changeCount: 2, isCurrent: false }], selectedWorktree: '/work/feature' })
    const row = wrapper.getComponent(GcUncommittedRow)
    expect(row.props('selected')).toBe(true)
    await row.trigger('click')
    expect(wrapper.emitted('inspectWorktree')).toEqual([['/work/feature']])
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('resets scroll for a new query and renders the filtered commit rather than its old source index', async () => {
    const wrapper = mountList()
    await nextTick()
    wrapper.element.scrollTop = COMMIT_ROW_HEIGHT_PX * 30
    await wrapper.trigger('scroll')
    await wrapper.setProps({ query: 'Commit 99' })
    expect(wrapper.element.scrollTop).toBe(0)
    const rows = wrapper.findAllComponents(GcCommitGraphRow)
    expect(rows).toHaveLength(1)
    expect(rows[0]!.props('commit').summary).toBe('Commit 99')
  })

  it('reuses projected graph rows and indexed edges when search edits keep the same matches', async () => {
    const parent = { ...makeCommit(2), summary: 'Matching parent' }
    const child = { ...makeCommit(1), summary: 'Matching child', parents: [parent.sha] }
    const other = { ...makeCommit(3), summary: 'Unrelated' }
    const wrapper = mountList([child, parent, other])
    await wrapper.setProps({ query: 'matching' })
    const canvas = wrapper.getComponent(GcCommitGraphCanvas)
    const rows = canvas.props('rows')
    const edges = canvas.props('edgeRows')
    expect(rows).toHaveLength(2)
    expect(edges).toHaveLength(1)
    expect(edges[0]!.edges[0]!.parentRow).toBe(1)

    await wrapper.setProps({ query: 'matching ' })
    expect(canvas.props('rows')).toBe(rows)
    expect(canvas.props('edgeRows')).toBe(edges)

    await wrapper.setProps({ query: 'Matching parent' })
    expect(canvas.props('rows')).toHaveLength(1)
    expect(canvas.props('rows')[0]!.row).toBe(0)
    expect(canvas.props('edgeRows')).toHaveLength(0)
  })

  it('navigates past the mounted window and focuses the target row', async () => {
    const wrapper = mountList(undefined, undefined, true)
    await nextTick()
    const last = FIXTURE_SIZE - 1
    expect(renderedIndices(wrapper)).not.toContain(last)
    await wrapper.trigger('keydown', { key: COMMIT_GRAPH_NAVIGATION_KEYS.last })
    await nextTick()
    expect(renderedIndices(wrapper)).toContain(last)
    expect(wrapper.element.scrollTop).toBe(FIXTURE_SIZE * COMMIT_ROW_HEIGHT_PX - VIEWPORT_HEIGHT_PX)
    expect(focusedRowIndex()).toBe(String(last))
    await wrapper.trigger('keydown', { key: COMMIT_GRAPH_NAVIGATION_KEYS.up })
    await nextTick()
    expect(focusedRowIndex()).toBe(String(last - 1))
    await wrapper.trigger('keydown', { key: COMMIT_GRAPH_NAVIGATION_KEYS.first })
    await nextTick()
    expect(wrapper.element.scrollTop).toBe(0)
    expect(renderedIndices(wrapper)).toContain(0)
    expect(focusedRowIndex()).toBe('0')
    await wrapper.trigger('keydown', { key: COMMIT_GRAPH_NAVIGATION_KEYS.up })
    await nextTick()
    expect(focusedRowIndex()).toBe('0')
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('moves the roving tabindex on focus change without changing the selection', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const wrapper = mountList(commits, undefined, true)
    await wrapper.setProps({ selectedSha: commits[2]!.sha })
    await nextTick()
    const tabbable = () => wrapper.findAllComponents(GcCommitGraphRow).filter(row => row.get('[data-commit-row-select]').attributes('tabindex') === '0')
    expect(renderedIndices(wrapper).length).toBeGreaterThan(1)
    expect(tabbable()).toHaveLength(1)
    expect(tabbable()[0]!.props('commit').sha).toBe(commits[2]!.sha)
    await wrapper.trigger('keydown', { key: COMMIT_GRAPH_NAVIGATION_KEYS.down })
    await nextTick()
    expect(tabbable()).toHaveLength(1)
    expect(tabbable()[0]!.props('commit').sha).toBe(commits[3]!.sha)
    expect(focusedRowIndex()).toBe('3')
    expect(wrapper.props('selectedSha')).toBe(commits[2]!.sha)
    expect(wrapper.findAllComponents(GcCommitGraphRow).filter(row => row.props('selected')).map(row => row.props('commit').sha)).toEqual([commits[2]!.sha])
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('exposes one tab stop for the whole history and none on ref triggers', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const refs = new Map(commits.map(commit => [commit.sha, [makeBranch(`topic-${commit.sha}`, commit.sha)]]))
    const wrapper = mountList(commits, refs, true)
    await nextTick()
    expect(wrapper.findAllComponents(GcCommitGraphRow).length).toBeGreaterThan(1)
    const triggers = wrapper.element.querySelectorAll('[data-ref-menu-trigger]')
    expect(triggers.length).toBeGreaterThan(1)
    for (const trigger of triggers) expect(trigger.getAttribute('tabindex')).toBe('-1')
    expect(wrapper.element.querySelectorAll('[tabindex="0"]')).toHaveLength(1)
  })

  it('exposes the virtualized history as a grid with absolute row positions', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const wrapper = mountList(commits)
    await wrapper.setProps({ selectedSha: commits[0]!.sha })
    expect(wrapper.attributes('role')).toBe('grid')
    expect(wrapper.attributes('aria-multiselectable')).toBe('true')
    expect(wrapper.attributes('aria-colcount')).toBe(String(GRAPH_COLUMN_IDS.length))
    expect(wrapper.attributes('aria-rowcount')).toBe(String(commits.length))
    const firstRows = wrapper.findAll('[role="row"]')
    expect(firstRows.length).toBeGreaterThan(1)
    expect(firstRows.length).toBeLessThan(commits.length)
    for (const row of firstRows) {
      const index = Number(row.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`).attributes(COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE))
      expect(row.attributes('aria-rowindex')).toBe(String(index + 1))
      expect(row.get(`button[${COMMIT_ROW_SELECT_ATTRIBUTE}]`).attributes('aria-rowindex')).toBeUndefined()
    }
    expect(firstRows[0]!.attributes('aria-selected')).toBe('true')
    const last = commits.length - 1
    wrapper.element.scrollTop = commits.length * COMMIT_ROW_HEIGHT_PX - VIEWPORT_HEIGHT_PX
    await wrapper.trigger('scroll')
    const lastRows = wrapper.findAll('[role="row"]')
    expect(lastRows.length).toBeGreaterThan(0)
    expect(lastRows.at(-1)!.attributes('aria-rowindex')).toBe(String(last + 1))
    expect(lastRows.at(-1)!.attributes('aria-selected')).toBe('false')
  })

  it('counts WIP rows in grid positions and exposes their selection', async () => {
    const commits = [makeCommit(0), makeCommit(1)]
    const wrapper = mountList(commits)
    await wrapper.setProps({
      worktrees: [{ path: '/work/feature', headOid: commits[0]!.sha, branchName: 'feature', changeCount: 3, isCurrent: false }],
      selectedWorktree: '/work/feature',
    })
    const rows = wrapper.findAll('[role="row"]')
    expect(rows).toHaveLength(commits.length + 1)
    expect(wrapper.attributes('aria-rowcount')).toBe(String(rows.length))
    expect(rows.map(row => row.attributes('aria-rowindex'))).toEqual(rows.map((_, index) => String(index + 1)))
    expect(wrapper.get('[data-uncommitted-row]').attributes('aria-selected')).toBe('true')
  })

  it('keeps an unmounted WIP row reachable and inspectable by keyboard', async () => {
    const commits = Array.from({ length: FIXTURE_SIZE }, (_, index) => makeCommit(index))
    const wrapper = mountList(commits, undefined, true)
    await wrapper.setProps({ worktrees: [{ path: '/work/late', headOid: commits.at(-1)!.sha, branchName: 'late', changeCount: 3, isCurrent: false }] })
    await nextTick()
    expect(wrapper.findAllComponents(GcUncommittedRow)).toHaveLength(0)
    await wrapper.trigger('keydown', { key: COMMIT_GRAPH_NAVIGATION_KEYS.last })
    await nextTick()
    await wrapper.trigger('keydown', { key: COMMIT_GRAPH_NAVIGATION_KEYS.up })
    await nextTick()
    const wip = wrapper.findAllComponents(GcUncommittedRow)
    expect(wip).toHaveLength(1)
    expect(document.activeElement).toBe(wip[0]!.element)
    expect(wip[0]!.attributes('tabindex')).toBe('0')
    await wip[0]!.trigger('click')
    expect(wrapper.emitted('inspectWorktree')).toEqual([['/work/late']])
    expect(wrapper.emitted('select')).toBeUndefined()
  })

  it('holds the focused row across a filter that keeps it and falls back when it is dropped', async () => {
    const wrapper = mountList(undefined, undefined, true)
    await nextTick()
    await wrapper.trigger('keydown', { key: COMMIT_GRAPH_NAVIGATION_KEYS.last })
    await nextTick()
    expect(focusedRowIndex()).toBe(String(FIXTURE_SIZE - 1))
    await wrapper.setProps({ query: 'Commit 99' })
    await nextTick()
    const rows = wrapper.findAllComponents(GcCommitGraphRow)
    expect(rows).toHaveLength(1)
    expect(rows[0]!.get('[data-commit-row-select]').attributes('tabindex')).toBe('0')
    await wrapper.setProps({ query: 'Commit 5' })
    await nextTick()
    const filtered = wrapper.findAllComponents(GcCommitGraphRow)
    expect(filtered.length).toBeGreaterThan(0)
    expect(filtered.filter(row => row.get('[data-commit-row-select]').attributes('tabindex') === '0')).toHaveLength(1)
    expect(filtered[0]!.get('[data-commit-row-select]').attributes('tabindex')).toBe('0')
  })

  it('marks clean worktree heads without fabricating WIP rows', async () => {
    const commits = [makeCommit(0)]
    const wrapper = mountList(commits)
    await wrapper.setProps({ worktrees: [{ path: '/work/clean', headOid: commits[0]!.sha, branchName: 'main', changeCount: 0, isCurrent: false }] })
    expect(wrapper.findAllComponents(GcCommitGraphRow)).toHaveLength(1)
    expect(wrapper.findAllComponents(GcUncommittedRow)).toHaveLength(0)
    expect(wrapper.get('[data-worktree-marker]').attributes('title')).toBe('/work/clean')
  })

  it('shows a linked worktree inside one branch pill', async () => {
    const commits = [makeCommit(0)]
    const branch = makeBranch('topic', commits[0]!.sha)
    const other = makeBranch('other', commits[0]!.sha)
    const wrapper = mountList(commits, new Map([[commits[0]!.sha, [other, branch]]]))
    await wrapper.setProps({ worktrees: [{ path: '/work/checkout-one', headOid: commits[0]!.sha, branchName: 'topic', changeCount: 1, isCurrent: false }],
      worktreeBranches: [{ path: '/work/checkout-one', branchName: 'topic' }] })
    expect(wrapper.findAllComponents(GcUncommittedRow)).toHaveLength(1)
    expect(wrapper.getComponent(GcRefChip).props('label')).toBe('topic')
    expect(wrapper.get('[data-worktree-marker]').element.closest('[data-ref-tone]')).not.toBeNull()
    expect(wrapper.getComponent(GcUncommittedRow).text()).not.toContain('topic')
  })

  it('loads near the end once per population and resumes paging for a query', async () => {
    const wrapper = mountList()
    await nextTick()
    await wrapper.setProps({ canLoadMore: true })
    wrapper.element.scrollTop = 2400
    await wrapper.trigger('scroll')
    await wrapper.trigger('scroll')
    expect(wrapper.emitted('loadMore')).toHaveLength(1)
    await wrapper.setProps({ loadingMore: true })
    await wrapper.trigger('scroll')
    expect(wrapper.emitted('loadMore')).toHaveLength(1)
    await wrapper.setProps({ contextKey: 'next', loadingMore: false, query: 'absent' })
    await wrapper.trigger('scroll')
    expect(wrapper.emitted('loadMore')).toHaveLength(2)
  })

})

it('shares hover ancestry with rows and canvas, then clears it after scrolling or changing owner', async () => {
  vi.useFakeTimers()
  const root = makeCommit(101)
  const child = { ...makeCommit(102), parents: [root.sha] }
  const other = makeCommit(103)
  const wrapper = mountList([child, root, other])
  const rows = wrapper.findAllComponents(GcCommitGraphRow)
  expect(rows).toHaveLength(3)
  rows[0]!.vm.$emit('hover', child.sha)
  await vi.advanceTimersByTimeAsync(GRAPH_HOVER_DELAY_MS)
  expect(rows[1]!.props('highlighted')).toBe(true)
  expect(rows[2]!.props('dimmed')).toBe(true)
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('ancestry')).toEqual(new Set([child.sha, root.sha]))
  await wrapper.trigger('scroll')
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('ancestry')).toBeNull()
  rows[0]!.vm.$emit('hover', child.sha)
  await vi.advanceTimersByTimeAsync(GRAPH_HOVER_DELAY_MS)
  await wrapper.setProps({ contextKey: 'new-owner' })
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('ancestry')).toBeNull()
})

it('mounts one delayed commit hovercard for the active row', async () => {
  vi.useFakeTimers()
  const commits = [makeCommit(301), makeCommit(302)]
  const wrapper = mountList(commits, new Map(), true)
  const buttons = wrapper.findAll('[data-commit-row-select]')
  expect(buttons).toHaveLength(commits.length)
  await buttons[0]!.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs - 1)
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
  await vi.advanceTimersByTimeAsync(1)
  await nextTick()
  expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
  expect(document.querySelector('[data-commit-hovercard]')?.textContent).toContain(commits[0]!.summary)
  await buttons[1]!.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs)
  await nextTick()
  expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
  expect(document.querySelector('[data-commit-hovercard]')?.textContent).toContain(commits[1]!.summary)
  await wrapper.trigger('scroll')
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
})

it('pins a long commit card after three seconds and keeps it through pointer leave', async () => {
  vi.useFakeTimers()
  const cardEnterAfterMs = COMMIT_HOVER.pinAfterMs / 3
  const commit = { ...makeCommit(303), body: 'long body\n'.repeat(FIXTURE_SIZE) }
  const wrapper = mountList([commit], new Map([[commit.sha, [makeBranch('topic', commit.sha)]]]), true)
  const row = wrapper.get('[data-commit-row-select]')
  await row.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs)
  await nextTick()
  expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
  await vi.advanceTimersByTimeAsync(cardEnterAfterMs)
  await row.trigger('mouseleave')
  const card = document.querySelector<HTMLElement>('[data-commit-hovercard]')!
  card.dispatchEvent(new MouseEvent('mouseenter'))
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.pinAfterMs - cardEnterAfterMs - 1)
  expect(document.querySelector('[data-hovercard-pin]')).toBeNull()
  await vi.advanceTimersByTimeAsync(1)
  await nextTick()
  expect(card.querySelector('[data-hovercard-pin]')).not.toBeNull()
  const body = card.querySelector<HTMLElement>('[data-commit-body]')!
  expect(body.classList.contains('overflow-y-auto')).toBe(true)
  expect(body.style.maxHeight).toBe(`${COMMIT_HOVER.bodyMaxHeightPx}px`)
  card.dispatchEvent(new MouseEvent('mouseleave'))
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.closeDelayMs)
  expect(document.querySelector('[data-commit-hovercard]')).toBe(card)
  expect(card.querySelector('[aria-label^="Copy ref:"]')).not.toBeNull()
  expect(card.querySelector('[data-ui="oid-token.copy"]')).not.toBeNull()
})

it('keeps keyboard-opened commit cards unpinned', async () => {
  vi.useFakeTimers()
  const wrapper = mountList([makeCommit(307)], new Map(), true)
  await wrapper.get('[data-commit-row-select]').trigger('focus')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs + COMMIT_HOVER.pinAfterMs)
  await nextTick()
  expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
  expect(document.querySelector('[data-hovercard-pin]')).toBeNull()
})

it('replaces a pinned commit only after another row opens and never mounts two cards', async () => {
  vi.useFakeTimers()
  const commits = [makeCommit(304), makeCommit(305)]
  const wrapper = mountList(commits, new Map(), true)
  const rows = wrapper.findAll('[data-commit-row-select]')
  expect(rows.length).toBe(commits.length)
  expect(rows.length).toBeGreaterThan(0)
  await rows[0]!.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs + COMMIT_HOVER.pinAfterMs)
  await nextTick()
  await rows[0]!.trigger('mouseleave')
  await rows[1]!.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs - 1)
  let cards = document.querySelectorAll('[data-commit-hovercard]')
  expect(cards.length).toBeGreaterThan(0)
  expect(cards).toHaveLength(1)
  expect(cards[0]?.textContent).toContain(commits[0]!.summary)
  await vi.advanceTimersByTimeAsync(1)
  await nextTick()
  cards = document.querySelectorAll('[data-commit-hovercard]')
  expect(cards.length).toBeGreaterThan(0)
  expect(cards).toHaveLength(1)
  expect(cards[0]?.textContent).toContain(commits[1]!.summary)
})

it('dismisses a pinned commit on Escape, outside click, and graph scroll', async () => {
  vi.useFakeTimers()
  const wrapper = mountList([makeCommit(306)], new Map(), true)
  const row = wrapper.get('[data-commit-row-select]')
  async function pin(): Promise<void> {
    await row.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs + COMMIT_HOVER.pinAfterMs)
    await nextTick()
    expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
    expect(document.querySelector('[data-hovercard-pin]')).not.toBeNull()
  }
  await pin()
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
  await nextTick()
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
  await pin()
  document.body.dispatchEvent(new Event('pointerdown', { bubbles: true }))
  await nextTick()
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs)
  await nextTick()
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
  await pin()
  await wrapper.trigger('scroll')
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
})

it('dismisses the commit card and document listeners when its filtered row disappears', async () => {
  vi.useFakeTimers()
  const commit = makeCommit(401)
  const wrapper = mountList([commit], new Map([[commit.sha, [makeBranch('topic', commit.sha)]]]), true)
  await wrapper.setProps({ query: 'topic' })
  const button = wrapper.get('[data-commit-row-select]')
  const add = vi.spyOn(document, 'addEventListener')
  await button.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs)
  await nextTick()
  expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
  const keydownListener = add.mock.calls.find(([name]) => name === 'keydown')?.[1]
  const scrollListener = add.mock.calls.find(([name, , capture]) => name === 'scroll' && capture === true)?.[1]
  expect(keydownListener).toBeDefined()
  expect(scrollListener).toBeDefined()
  const remove = vi.spyOn(document, 'removeEventListener')
  await wrapper.setProps({ refsBySha: new Map() })
  expect(wrapper.findAllComponents(GcCommitGraphRow)).toHaveLength(0)
  expect(button.element.isConnected).toBe(false)
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
  expect(remove).toHaveBeenCalledWith('keydown', keydownListener)
  expect(remove).toHaveBeenCalledWith('scroll', scrollListener, true)
})

it('preserves WIP keyboard inspection and clears hover when the WIP identity is recycled', async () => {
  vi.useFakeTimers()
  const commits = [makeCommit(1), makeCommit(2)]
  const worktree = { path: '/current', headOid: commits[0]!.sha, branchName: 'main', changeCount: 1, isCurrent: true }
  const wrapper = mountList(commits, new Map(), true)
  await wrapper.setProps({ worktrees: [worktree] })
  const row = wrapper.get<HTMLElement>('[data-uncommitted-row]')
  row.element.focus()
  expect(document.activeElement).toBe(row.element)
  expect(row.find('[data-open-worktree]').exists()).toBe(false)
  await row.trigger('keydown', { key: 'Enter' })
  await row.trigger('keydown', { key: ' ' })
  expect(wrapper.emitted('inspectWorktree')).toEqual([['/current'], ['/current']])
  await row.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(GRAPH_HOVER_DELAY_MS)
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('ancestry')).toContain(`worktree:${worktree.path}`)
  await wrapper.setProps({ worktrees: [{ ...worktree, headOid: commits[1]!.sha }] })
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('ancestry')).toBeNull()
})

it('dims newer full rows and WIPs without dimming unknown older history', async () => {
  vi.useFakeTimers()
  const older = { ...makeCommit(201), parents: ['unloaded'] }
  const hovered = { ...makeCommit(202), parents: [older.sha] }
  const newer = { ...makeCommit(203), parents: [hovered.sha] }
  const unknown = { ...makeCommit(204), parents: ['unloaded'] }
  const wrapper = mountList([newer, hovered, older, unknown])
  await wrapper.setProps({ worktrees: [{ path: '/topic', headOid: newer.sha, branchName: 'topic', changeCount: 1, isCurrent: true }] })
  const rows = wrapper.findAllComponents(GcCommitGraphRow)
  rows[1]!.vm.$emit('hover', hovered.sha)
  await vi.advanceTimersByTimeAsync(GRAPH_HOVER_DELAY_MS)
  expect(rows.map(row => row.props('dimmed'))).toEqual([true, false, false, false])
  expect(wrapper.getComponent(GcUncommittedRow).props('dimmed')).toBe(true)
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('dimmedShas')).toEqual(new Set([newer.sha, 'worktree:/topic']))
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('dimUnrelated')).toBe(false)
})
