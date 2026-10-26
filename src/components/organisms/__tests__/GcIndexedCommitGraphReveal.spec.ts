import { h, markRaw, nextTick } from 'vue'
import { createPinia } from 'pinia'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitGraphCanvas from '@/components/molecules/GcCommitGraphCanvas.vue'
import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { applyInterfaceScale } from '@/composables/interfaceScale'
import { historyScrollSurface } from '@/composables/historyScrollAnchor'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_HOVER_NODE_LIMIT } from '@/constants/graphWorkspace'
import { COMMIT_ROW_SELECT_ATTRIBUTE } from '@/constants/graphRefMenu'
import { COMMIT_HOVER, COMMIT_HOVER_KEYS } from '@/constants/commitHover'
import { COMMIT_DETAILS_SHORTCUT } from '@/constants/keyboardShortcuts'
import { INDEX_POLL_MS, INDEX_RECOVERY_MS, INDEX_ROW_HEIGHT, logicalScroll, physicalScroll } from '@/composables/useIndexedHistory'
import { INDEX_FAILURE_MAX_ATTEMPTS } from '@/constants/indexedHistory'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { CommitNode, GraphLayoutRow } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getCommitRange: vi.fn(), getCommitPosition: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.useFakeTimers(); vi.resetAllMocks() })
afterEach(() => { applyInterfaceScale(100); vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals() })
const TOTAL = 1_000_000
const OLD_POSITION = 500_000
function commitAt(index: number): CommitNode {
  return { ...childCommit, sha: index.toString(16).padStart(40, '0'), parents: [], summary: `Indexed commit ${index}` }
}
function layoutAt(index: number, row = index): GraphLayoutRow {
  return { sha: commitAt(index).sha, row, lane: 0, edges: [] }
}
function layoutFor(count: number): GraphLayoutRow[] {
  return Array.from({ length: count }, (_, index) => layoutAt(index))
}

it('places a saved history anchor after its commit enters the index', async () => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  const anchor = { sha: commitAt(40).sha, offset: 11 }
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'scroll-snapshot', indexedCount: 1, totalCount: 1000, isComplete: false,
  } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'scroll-snapshot', indexedCount: 50, totalCount: 1000, isComplete: false,
  } })
  commands.getCommitPosition.mockResolvedValueOnce({ status: 'ok', data: null })
    .mockResolvedValueOnce({ status: 'ok', data: 40 })
  commands.getCommitRange.mockImplementation(async (_repo, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: 50, isComplete: false,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'scroll-restore', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  await vi.advanceTimersByTimeAsync(32)
  const element = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]').element
  const surface = historyScrollSurface(element)
  expect(surface).toBeDefined()
  expect(surface?.restore(anchor)).toBeNull()
  expect(surface?.capture(0)).toEqual(anchor)
  expect(element.scrollTop).toBe(0)
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS + 32)
  expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
  expect(element.scrollTop).toBe(physicalScroll(40 * INDEX_ROW_HEIGHT + anchor.offset, 1000, 560))
})

it('publishes one repository identified message after eight genuine range failures', async () => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'snapshot', indexedCount: 1, totalCount: 1, isComplete: true,
  } })
  commands.getCommitRange.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'History rows failed' } })
  const pinia = createPinia()
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'range-failure', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [pinia], stubs: { GcCommitGraphCanvas: true } },
  })
  await vi.advanceTimersByTimeAsync(32)
  expect(commands.getCommitRange).toHaveBeenCalledTimes(1)
  for (let attempt = 1; attempt < INDEX_FAILURE_MAX_ATTEMPTS - 1; attempt += 1) {
    await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS + 32)
  }
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS - 1)
  expect(useMessagesStore(pinia).items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS + 32)
  const messages = useMessagesStore(pinia).items
  expect(commands.getCommitRange).toHaveBeenCalledTimes(INDEX_FAILURE_MAX_ATTEMPTS)
  expect(messages).toHaveLength(1)
  expect(messages[0]).toMatchObject({ text: 'History rows failed', count: 1,
    identity: { kind: 'indexing', subject: JSON.stringify(['/repo', null, JSON.stringify(['snapshot', 0, 1, null])]) },
    failure: { kind: 'indexing', repository: '/repo', code: 'git' } })
  expect(useBackgroundTasksStore(pinia).failures.filter(failure => failure.kind === 'indexing' && failure.repoPath === '/repo')).toHaveLength(1)
  wrapper.unmount()
})

it('keeps identical indexing failures separate by repository during recovery', () => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.repoPath = '/first'
  repository.commitIndexError = { code: 'git', message: 'Index unavailable' }
  const mountGraph = (repositoryKey: string) => mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey, contextKey: repositoryKey, seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [pinia], stubs: { GcCommitGraphCanvas: true } },
  })
  const first = mountGraph('/first')
  repository.repoPath = '/second'
  const second = mountGraph('/second')
  const messages = useMessagesStore(pinia)
  expect(messages.items).toHaveLength(2)
  expect(new Set(messages.items.map(item => item.identity.subject)).size).toBe(2)
  first.unmount()
  expect(messages.items).toHaveLength(2)
  expect(messages.items.map(item => item.failure?.repository)).toEqual(['/first', '/second'])
  second.unmount()
  expect(messages.items).toHaveLength(2)
})

it('opens the commit card in unfiltered indexed history and focuses it from the row', async () => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
  const commit = commitAt(0)
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: {
      repositoryKey: '/repo', contextKey: 'commit-card', seedFilter: null,
      commits: [commit], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  const button = wrapper.get<HTMLElement>('[data-commit-row-select]')
  expect(button.attributes('title')).toBeUndefined()
  expect(button.attributes('aria-haspopup')).toBe('dialog')
  expect(button.attributes('aria-expanded')).toBe('false')
  expect(button.attributes('aria-keyshortcuts')).toBe(COMMIT_HOVER_KEYS.shortcut)
  await button.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs)
  await nextTick()
  expect(document.querySelector('[data-commit-hovercard]')?.textContent).toContain(commit.summary)
  expect(button.attributes('aria-expanded')).toBe('true')
  expect(button.attributes('aria-controls')).toBe(document.querySelector('[data-commit-hovercard]')?.id)
  await button.trigger('keydown', { key: COMMIT_DETAILS_SHORTCUT.keys[0], altKey: true })
  await nextTick()
  await nextTick()
  expect(document.activeElement).toBe(document.querySelector('[data-commit-hovercard]'))
  document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key: COMMIT_HOVER_KEYS.dismiss, bubbles: true }))
  await nextTick()
  expect(document.activeElement).toBe(button.element)
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
  await button.trigger('mouseenter')
  await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs)
  await nextTick()
  await wrapper.get('[data-ui="indexed-history-scroll"]').trigger('scroll')
  expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
  expect(button.attributes('aria-expanded')).toBe('false')
})

it('marks every selected indexed commit as pressed', () => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
  const commits = [commitAt(0), commitAt(1), commitAt(2)]
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'multi-selection', seedFilter: null,
      commits, layout: layoutFor(commits.length), refsBySha: new Map(), selectedSha: commits[0]!.sha,
      selectionShas: new Set(commits.map(commit => commit.sha)), now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  const rows = wrapper.findAll('[data-commit-row]')
  expect(rows.length).toBeGreaterThan(0)
  expect(rows.map(row => row.attributes('data-commit-sha'))).toEqual(commits.map(commit => commit.sha))
  for (const row of rows) expect(row.get(`[${COMMIT_ROW_SELECT_ATTRIBUTE}]`).attributes('aria-pressed')).toBe('true')
})

it('resolves deep selection ranges from indexed commit positions and keeps missing endpoints unresolved', async () => {
  const firstPosition = 7000
  const lastPosition = 7002
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'deep-range', indexedCount: 10_000, totalCount: 10_000, isComplete: true,
  } })
  commands.getCommitPosition.mockImplementation(async (_repo, _snapshot, sha) => ({
    status: 'ok', data: sha === 'missing' ? null : Number.parseInt(sha, 16),
  }))
  commands.getCommitRange.mockImplementation(async (_repo, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: 10_000, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'deep-range', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  await vi.advanceTimersByTimeAsync(50)
  const resolved = await wrapper.vm.resolveCommitRange(commitAt(firstPosition).sha, commitAt(lastPosition).sha)
  expect(resolved).toEqual({ status: 'resolved', shas: [
    commitAt(firstPosition).sha, commitAt(firstPosition + 1).sha, commitAt(lastPosition).sha,
  ] })
  const unresolved = await wrapper.vm.resolveCommitRange('missing', commitAt(lastPosition).sha)
  expect(unresolved).toEqual({ status: 'unresolved', reason: 'endpoint-missing' })
  const rangeCalls = commands.getCommitRange.mock.calls
  expect(rangeCalls.length).toBeGreaterThan(0)
  expect(rangeCalls.some(([, request]) => request.start === firstPosition && request.snapshot === 'deep-range')).toBe(true)
})

// see NGG-1964
it('retries a failed commit index and clears its repository error', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.repoPath = '/repo'
  repository.commitIndexError = { code: 'git', message: 'Index unavailable' }
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    refs: [], snapshot: 'retry', indexedCount: 0, totalCount: 0, isComplete: true,
  } })
  mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'retry-index', seedFilter: null,
      commits: [], layout: [], refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [pinia], stubs: { GcCommitGraphCanvas: true, GcCommitGraphRow: true } },
  })
  const message = useMessagesStore(pinia).items.find(item => item.key === 'history-index:/repo')

  expect(message).toBeDefined()
  await useMessagesStore(pinia).act(message!.id)

  expect(commands.getCommitIndexStatus).toHaveBeenCalledWith('/repo', null, true)
  expect(repository.commitIndexError).toBeNull()
})

it('reveals and selects a clean worktree through its indexed HEAD commit', async () => {
  const head = commitAt(OLD_POSITION)
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'million', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: OLD_POSITION })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: TOTAL, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const worktree = { path: '/clean', headOid: head.sha, branchName: 'topic', changeCount: 0, isCurrent: false }
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'clean-worktree', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null,
      revealTarget: { kind: 'worktree', path: worktree.path }, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [worktree], selectedWorktree: worktree.path,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit', 'selected'], template: '<div :data-rendered-sha="commit.sha" :data-selected="selected">{{ commit.summary }}</div>' },
    } },
  })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'million', head.sha)
  expect(wrapper.findAll('[data-uncommitted-row]')).toHaveLength(0)
  const scroll = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]').element.scrollTop
  expect(logicalScroll(scroll, TOTAL, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(OLD_POSITION - 1)
  expect(wrapper.get(`[data-rendered-sha="${head.sha}"]`).attributes('data-selected')).toBe('true')
})

it('does not repeat a clean worktree reveal after a status refresh', async () => {
  const head = commitAt(OLD_POSITION)
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'million', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: OLD_POSITION })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: TOTAL, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const worktree = { path: '/clean', headOid: head.sha, branchName: 'topic', changeCount: 0, isCurrent: false }
  const revealTarget = { kind: 'worktree' as const, path: worktree.path }
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'stable-clean-reveal', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null, revealTarget, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [worktree], selectedWorktree: worktree.path,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true, GcCommitGraphRow: true } },
  })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  const manualScroll = physicalScroll((OLD_POSITION + 1000) * INDEX_ROW_HEIGHT, TOTAL, 560)
  surface.element.scrollTop = manualScroll
  await surface.trigger('scroll')
  await wrapper.setProps({ worktrees: [{ ...worktree }] })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledTimes(1)
  expect(surface.element.scrollTop).toBe(manualScroll)
  await wrapper.setProps({ revealTarget: { ...revealTarget } })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
  expect(logicalScroll(surface.element.scrollTop, TOTAL, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(OLD_POSITION - 1)
})

it('keeps the indexed virtualizer and emits only a Ctrl drag drop on hydrated commits', async () => {
  applyInterfaceScale(150)
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
  const commits = Array.from({ length: 3 }, (_, index) => commitAt(index))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'reorder', seedFilter: null, commits, layout: layoutFor(commits.length),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
      reorderableShas: new Set(commits.map(commit => commit.sha)), reorderReason: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit', 'reorderModifierHeld'], template: '<div :draggable="reorderModifierHeld" data-commit-row :data-commit-sha="commit.sha">{{ commit.summary }}</div>' },
    } },
  })
  expect(commits.length).toBeGreaterThan(0)
  expect(wrapper.findAll('[data-index-row]')).toHaveLength(commits.length)
  const transfer = { setData: vi.fn(), effectAllowed: '', dropEffect: '' }
  const fire = (target: Element, type: string, values: Record<string, unknown>) => {
    const event = new Event(type, { bubbles: true, cancelable: true })
    Object.assign(event, { dataTransfer: transfer, ...values })
    target.dispatchEvent(event)
    return event
  }
  const source = wrapper.get(`[data-commit-sha="${commits[0]!.sha}"]`).element
  expect(fire(source, 'dragstart', { ctrlKey: false }).defaultPrevented).toBe(true)
  expect(wrapper.find('[data-reorder-status]').exists()).toBe(false)
  fire(source, 'dragstart', { ctrlKey: true })
  const scaledClientY = Math.round((2 * INDEX_ROW_HEIGHT + 1) * 1.5)
  fire(wrapper.get('[data-ui="indexed-history-scroll"]').element, 'dragover', { clientY: scaledClientY, ctrlKey: true })
  await nextTick()
  expect(wrapper.findAll('[data-reorder-indicator]')).toHaveLength(1)
  fire(wrapper.get('[data-ui="indexed-history-scroll"]').element, 'drop', { clientY: scaledClientY, ctrlKey: true })
  expect(wrapper.emitted('reorder')).toEqual([[{ sourceSha: commits[0]!.sha, targetSha: commits[2]!.sha, before: true }]])
})

it('cancels an indexed Ctrl drag on Escape and dragend without a drop', async () => {
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
  const commits = Array.from({ length: 3 }, (_, index) => commitAt(index))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'reorder-cancel', seedFilter: null, commits, layout: layoutFor(commits.length),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
      reorderableShas: new Set(commits.map(commit => commit.sha)), reorderReason: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit', 'reorderModifierHeld'], template: '<div :draggable="reorderModifierHeld" data-commit-row :data-commit-sha="commit.sha">{{ commit.summary }}</div>' },
    } },
  })
  expect(commits.length).toBeGreaterThan(0)
  const source = wrapper.get(`[data-commit-sha="${commits[0]!.sha}"]`).element
  const surface = wrapper.get('[data-ui="indexed-history-scroll"]').element
  const transfer = { setData: vi.fn(), effectAllowed: '', dropEffect: '' }
  const fire = (target: EventTarget, type: string, values: Record<string, unknown>) => {
    const event = new Event(type, { bubbles: true, cancelable: true })
    Object.assign(event, { dataTransfer: transfer, ...values })
    target.dispatchEvent(event)
  }
  expect(source.getAttribute('draggable')).toBe('false')
  window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Control', ctrlKey: true }))
  await nextTick()
  expect(source.getAttribute('draggable')).toBe('true')
  fire(source, 'dragstart', { ctrlKey: true })
  fire(surface, 'dragover', { clientY: 2 * INDEX_ROW_HEIGHT + 1, ctrlKey: true })
  await nextTick()
  expect(wrapper.findAll('[data-reorder-indicator]')).toHaveLength(1)
  window.dispatchEvent(new KeyboardEvent('keyup', { key: 'Control' }))
  window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
  fire(window, 'dragend', {})
  await nextTick()
  expect(source.getAttribute('draggable')).toBe('false')
  expect(wrapper.find('[data-reorder-status]').exists()).toBe(false)
  expect(wrapper.find('[data-reorder-indicator]').exists()).toBe(false)
  fire(surface, 'drop', { clientY: 2 * INDEX_ROW_HEIGHT + 1, ctrlKey: false })
  expect(wrapper.emitted('reorder')).toBeUndefined()
})

it.each([256, 5000])('automatically reveals an old branch beyond a %i-node provisional window through its indexed position', async (seedCount) => {
  const target = commitAt(OLD_POSITION)
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'million', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: OLD_POSITION })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: TOTAL, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'tab-one', seedFilter: null,
      commits: Array.from({ length: seedCount }, (_, index) => commitAt(index)), layout: layoutFor(seedCount),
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
  expect(commands.getCommitRange.mock.calls.some(([, { start, count }]) => start <= OLD_POSITION && start + count > OLD_POSITION)).toBe(true)
  expect(commands.getCommitRange.mock.calls.every(([, { count }]) => count <= 1024)).toBe(true)
})

it('hydrates an indexed reveal without scanning loaded nodes on successive range loads', async () => {
  const target = commitAt(OLD_POSITION)
  const mapValues = Map.prototype.values
  let scannedNodeMaps = 0
  vi.spyOn(Map.prototype, 'values').mockImplementation(function (this: Map<unknown, unknown>) {
    const entry = this.entries().next().value
    if (entry !== undefined && typeof entry[0] === 'number' && typeof entry[1] === 'object'
      && entry[1] !== null && 'summary' in entry[1] && 'sha' in entry[1]) scannedNodeMaps += 1
    return mapValues.call(this)
  })
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'indexed-reveal-map', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: OLD_POSITION })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: TOTAL, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'indexed-reveal-map', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: target.sha,
      revealTarget: { kind: 'commit', sha: target.sha }, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true, GcCommitGraphRow: true } },
  })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitRange.mock.calls.length).toBeGreaterThan(1)
  const hydrated = wrapper.emitted('hydrate') ?? []
  expect(hydrated.length).toBeGreaterThan(0)
  expect(hydrated.some(([node]) => (node as CommitNode).sha === target.sha)).toBe(true)
  expect(scannedNodeMaps).toBe(0)
})

it('shows the known full track before ingestion and hydrates a scrubbed skeleton without another scroll', async () => {
  let indexedCount = 0
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'growing', indexedCount, totalCount: TOTAL, isComplete: false } })
  commands.getCommitIndexProgress.mockImplementation(async () => ({ status: 'ok', data: { refs: [], snapshot: 'growing', indexedCount, totalCount: TOTAL, isComplete: false } }))
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: start + count, isComplete: false, layoutPending: false, nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'tab-growing', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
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
  expect(wrapper.get(`[data-index-row="${OLD_POSITION}"]`).attributes('aria-busy')).toBe('true')
  expect(wrapper.get(`[data-index-row="${OLD_POSITION}"]`).text()).toBe('')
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
  expect(calls.every(([, { start, count }]) => start + count <= indexedCount && count <= 1024)).toBe(true)
})

it('lays out only provisional viewport rows while the durable index status is pending', async () => {
  let resolveStatus: (value: unknown) => void = () => { throw new Error('status request did not start') }
  commands.getCommitIndexStatus.mockReturnValue(new Promise(resolve => { resolveStatus = resolve }))
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: start + count, isComplete: false, layoutPending: false, nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'provisional', seedFilter: null,
      commits: Array.from({ length: 5000 }, (_, index) => commitAt(index)), layout: layoutFor(5000),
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
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('rows').length).toBeLessThanOrEqual(38)
  await wrapper.get('[data-index-row="0"]').trigger('click')
  expect(wrapper.emitted('select')).toEqual([[commitAt(0).sha]])
  expect(wrapper.emitted('hydrate')).toEqual([[commitAt(0)]])
  resolveStatus({ status: 'ok', data: { refs: [], snapshot: 'ready', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  await vi.advanceTimersByTimeAsync(120)
  expect(commands.getCommitRange.mock.calls.length).toBeGreaterThan(0)
  expect(wrapper.get('[data-index-row="0"]').text()).toContain(commitAt(0).summary)
  expect(wrapper.findAll('[data-index-row]')).toHaveLength(mounted.length)
  expect(wrapper.getComponent(GcCommitGraphCanvas).props('rows').length).toBeLessThanOrEqual(38)
})

it('reveals an offscreen provisional SHA with worktree offsets and hands off to durable position lookup', async () => {
  let resolveStatus: (value: unknown) => void = () => { throw new Error('status did not start') }
  commands.getCommitIndexStatus.mockReturnValue(new Promise(resolve => { resolveStatus = resolve }))
  commands.getCommitPosition.mockImplementation(async (_path: string, _snapshot: string, sha: string) => ({ status: 'ok', data: Number.parseInt(sha, 16) }))
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: start + count, isComplete: false, layoutPending: false, nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const worktrees = [
    { path: '/repo', headOid: commitAt(0).sha, branchName: 'main', changeCount: 1, isCurrent: true },
    { path: '/worker', headOid: commitAt(3).sha, branchName: 'topic', changeCount: 2, isCurrent: false },
  ]
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'provisional-worktrees', seedFilter: null,
      commits: Array.from({ length: 5000 }, (_, index) => commitAt(index)), layout: layoutFor(5000),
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
  expect(wrapper.get('[data-index-row="1"]').text()).toContain(commitAt(0).summary)
  await wrapper.get('[data-index-row="4"]').trigger('click')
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
  resolveStatus({ status: 'ok', data: { refs: [], snapshot: 'durable', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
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
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'large-complete', indexedCount: population, totalCount: population, isComplete: true } })
  commands.getCommitPosition.mockImplementation(async (_path: string, _snapshot: string, sha: string) => ({ status: 'ok', data: Number.parseInt(sha, 16) }))
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: population, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const worktrees = [{ path: '/repo', headOid: commitAt(0).sha, branchName: 'main', changeCount: 1, isCurrent: true }]
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'resized-tag', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1), refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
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
  await vi.advanceTimersByTimeAsync(160)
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
  expect(commands.getCommitPosition).toHaveBeenCalledTimes(2)
  expect(commands.getCommitRange.mock.calls.length).toBeGreaterThan(0)
  expect(commands.getCommitRange.mock.calls.every(([, { count: requested }]) => requested <= 1024)).toBe(true)
})

it('inspects a focused WIP exactly once for Enter or Space and isolates its inline Open action', async () => {
  commands.getCommitIndexStatus.mockImplementation(() => new Promise(() => {}))
  const worktrees = [{ path: '/worker', headOid: childCommit.sha, branchName: 'topic', changeCount: 1, isCurrent: false }]
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: { repositoryKey: '/repo', contextKey: 'keyboard', seedFilter: null, commits: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }], refsBySha: new Map(), selectedSha: null, now: 0, widths: GRAPH_COLUMN_DEFAULTS, worktrees, selectedWorktree: null, worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null },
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

it('selects a focused indexed commit only once when Enter activates its button', async () => {
  commands.getCommitIndexStatus.mockImplementation(() => new Promise(() => {}))
  const commits = [commitAt(0), commitAt(1)]
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: {
      repositoryKey: '/repo', contextKey: 'keyboard-commit', seedFilter: null,
      commits, layout: layoutFor(commits.length), refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  const button = wrapper.get<HTMLButtonElement>(`[${COMMIT_ROW_SELECT_ATTRIBUTE}="${commits[1]!.sha}"]`)
  button.element.focus()
  expect(document.activeElement).toBe(button.element)
  const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
  button.element.dispatchEvent(enter)
  if (!enter.defaultPrevented) button.element.click()
  await nextTick()
  expect(wrapper.emitted('select')).toEqual([[commits[1]!.sha]])
  expect(wrapper.emitted('hydrate')).toEqual([[commits[1]]])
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
  const wrapper = mount({ render: () => h(GcIndexedCommitGraph, { repositoryKey: '/repo', contextKey: 'bounded-seed', seedFilter: null, commits, layout: layoutFor(sourceCount), refsBySha: new Map(), selectedSha: null, now: 0, widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null, worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null }) }, {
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

it('groups three distinct WIP HEADs before their own commit rows and keeps keyboard focus and scroll anchor stable', async () => {
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
  const worktrees = [
    { path: '/repo', headOid: commitAt(0).sha, branchName: 'main', changeCount: 1, isCurrent: true },
    { path: '/mid', headOid: commitAt(5).sha, branchName: 'mid', changeCount: 1, isCurrent: false },
    { path: '/worker', headOid: commitAt(10).sha, branchName: 'topic', changeCount: 2, isCurrent: false },
  ]
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: {
      repositoryKey: '/repo', contextKey: 'three-heads', seedFilter: null,
      commits: Array.from({ length: 20 }, (_, index) => commitAt(index)), layout: layoutFor(20),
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
  expect(wrapper.findAll('[data-uncommitted-row]')).toHaveLength(3)
  expect(wrapper.get('[data-index-row="0"]').attributes('data-worktree-path')).toBe('/repo')
  expect(wrapper.get('[data-index-row="1"]').text()).toContain(commitAt(0).summary)
  expect(wrapper.get('[data-index-row="6"]').attributes('data-worktree-path')).toBe('/mid')
  expect(wrapper.get('[data-index-row="7"]').text()).toContain(commitAt(5).summary)
  expect(wrapper.get('[data-index-row="12"]').attributes('data-worktree-path')).toBe('/worker')
  expect(wrapper.get('[data-index-row="13"]').text()).toContain(commitAt(10).summary)

  const first = wrapper.get<HTMLElement>('[data-index-row="0"]')
  first.element.focus()
  await first.trigger('keydown', { key: 'ArrowDown' })
  expect(document.activeElement?.getAttribute('data-index-row')).toBe('1')

})

it('preserves commit focus after removing a focused worktree row', async () => {
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
  const removedWorktree = { path: '/removed', headOid: commitAt(15).sha, branchName: 'removed', changeCount: 1, isCurrent: false }
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: {
      repositoryKey: '/repo', contextKey: 'removed-focused-worktree', seedFilter: null,
      commits: Array.from({ length: 100 }, (_, index) => commitAt(index)), layout: layoutFor(100),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [removedWorktree], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div :data-rendered-sha="commit.sha">{{ commit.summary }}</div>' },
    } },
  })

  const removedRow = wrapper.find<HTMLElement>('[data-worktree-path="/removed"]')
  expect(removedRow.exists()).toBe(true)
  removedRow.element.focus()
  await wrapper.setProps({ worktrees: [] })
  await nextTick()
  expect(document.activeElement).not.toBe(removedRow.element)

  const focusedCommit = wrapper.get<HTMLElement>('[data-index-row="30"]')
  expect(focusedCommit.text()).toContain(commitAt(30).summary)
  focusedCommit.element.focus()
  await wrapper.setProps({ worktrees: [{ path: '/inserted', headOid: commitAt(5).sha, branchName: 'inserted', changeCount: 1, isCurrent: false }] })
  await nextTick()

  const relocatedCommit = wrapper.get<HTMLElement>('[data-index-row="31"]')
  expect(relocatedCommit.text()).toContain(commitAt(30).summary)
  expect(document.activeElement).toBe(relocatedCommit.element)
})

it.each([false, true])('preserves scrolled/focused commit identity across catalog reset and late WIP insertion, delayed range: %s', async delayRange => {
  const commitCount = 100
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'live', indexedCount: commitCount, totalCount: commitCount, isComplete: true } })
  let holdRange = false
  let resolveRange: (() => void) | null = null
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => {
    const result = { status: 'ok' as const, data: {
      snapshot, start, layoutPending: false, indexedCount: commitCount, isComplete: true,
      nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
    } }
    if (holdRange) return new Promise<typeof result>(resolve => { resolveRange = () => resolve(result) })
    return result
  })
  let resolveLate: (value: { status: 'ok'; data: number }) => void = () => { throw new Error('late lookup did not start') }
  commands.getCommitPosition.mockImplementation(async (_path: string, _snapshot: string, sha: string) => {
    if (sha === commitAt(2).sha) return new Promise(resolve => { resolveLate = resolve })
    return { status: 'ok', data: Number.parseInt(sha, 16) }
  })
  const initialWorktrees = [{ path: '/worker', headOid: commitAt(15).sha, branchName: 'topic', changeCount: 1, isCurrent: false }]
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: {
      repositoryKey: '/repo', contextKey: 'late-insertion', seedFilter: null,
      commits: Array.from({ length: commitCount }, (_, index) => commitAt(index)), layout: layoutFor(commitCount),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: initialWorktrees, selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div :data-rendered-sha="commit.sha">{{ commit.summary }}</div>' },
    } },
  })
  await vi.advanceTimersByTimeAsync(160)
  expect(wrapper.get('[data-index-row="4"]').text()).toContain(commitAt(4).summary)
  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  expect((commitCount + initialWorktrees.length) * INDEX_ROW_HEIGHT - 560).toBeGreaterThan(5 * INDEX_ROW_HEIGHT)
  surface.element.scrollTop = 4 * INDEX_ROW_HEIGHT
  await surface.trigger('scroll')
  const focusRow = wrapper.get<HTMLElement>('[data-index-row="4"]')
  focusRow.element.focus()
  const beforeScroll = surface.element.scrollTop

  holdRange = delayRange
  await wrapper.setProps({ worktrees: [...initialWorktrees, { path: '/late', headOid: commitAt(2).sha, branchName: 'late', changeCount: 1, isCurrent: false }] })
  await vi.advanceTimersByTimeAsync(160)
  if (delayRange) {
    expect(resolveRange).not.toBeNull()
    expect(wrapper.get('[data-index-row="4"]').attributes('aria-label')).toBeUndefined()
    expect(wrapper.get('[data-index-row="4"]').text()).toContain(commitAt(4).summary)
    expect(document.activeElement).not.toBe(wrapper.get('[data-index-row="4"]').element)
    holdRange = false
    const finishRange = resolveRange as (() => void) | null
    if (finishRange === null) throw new Error('reset range was not requested')
    finishRange()
    await vi.advanceTimersByTimeAsync(160)
  }
  expect(wrapper.get('[data-index-row="4"]').text()).toContain(commitAt(4).summary)
  expect(document.activeElement).toBe(wrapper.get('[data-index-row="4"]').element)

  resolveLate({ status: 'ok', data: 2 })
  await vi.advanceTimersByTimeAsync(160)

  expect(wrapper.get('[data-index-row="5"]').text()).toContain(commitAt(4).summary)
  expect(document.activeElement?.getAttribute('data-index-row')).toBe('5')
  expect(surface.element.scrollTop).toBe(beforeScroll + INDEX_ROW_HEIGHT)
})

it('keeps WIP connector edges through the viewport in cold-seed mode with more WIPs than fit on screen', async () => {
  commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
  const commits = Array.from({ length: 200 }, (_, index) => commitAt(index))
  const worktrees = Array.from({ length: 40 }, (_, index) => ({
    path: `/work/${index}`, headOid: commitAt(index * 5).sha, branchName: `feature-${index}`, changeCount: 1, isCurrent: index === 0,
  }))
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'cold-many-wip', seedFilter: null,
      commits, layout: layoutFor(commits.length), refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees, selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  await nextTick()
  const edgeRows = wrapper.findComponent(GcCommitGraphCanvas).props('edgeRows')
  const wipEdgeRows = edgeRows.filter(row => row.worktree === true)
  expect(wipEdgeRows).toHaveLength(40)
  expect(wipEdgeRows.every(row => row.edges.length === 1)).toBe(true)
})

it('re-reveals the same worktree path after a snapshot relocates its group to a different row', async () => {
  commands.getCommitPosition.mockImplementation(async (_path: string, _snapshot: string, sha: string) => ({ status: 'ok', data: Number.parseInt(sha, 16) }))
  let resolveStatus: (value: unknown) => void = () => { throw new Error('status did not start') }
  commands.getCommitIndexStatus.mockReturnValue(new Promise(resolve => { resolveStatus = resolve }))
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, indexedCount: start + count, isComplete: false, layoutPending: false, nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const worktree = { path: '/worker', headOid: commitAt(0).sha, branchName: 'topic', changeCount: 1, isCurrent: false }
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'relocate-reveal', seedFilter: null,
      commits: Array.from({ length: 10 }, (_, index) => commitAt(index)), layout: layoutFor(10),
      refsBySha: new Map(), selectedSha: null, revealTarget: { kind: 'worktree', path: worktree.path }, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [worktree], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div :data-rendered-sha="commit.sha">{{ commit.summary }}</div>' },
    } },
  })
  await nextTick()
  expect(wrapper.get('[data-index-row="0"]').attributes('data-worktree-path')).toBe(worktree.path)
  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  surface.element.scrollTop = 5 * INDEX_ROW_HEIGHT
  await surface.trigger('scroll')
  const scrolled = surface.element.scrollTop
  expect(scrolled).toBeGreaterThan(0)

  const relocatedWorktree = { ...worktree, headOid: commitAt(5).sha }
  resolveStatus({ status: 'ok', data: { refs: [], snapshot: 'relocated', indexedCount: 10, totalCount: 10, isComplete: true } })
  await vi.advanceTimersByTimeAsync(160)
  await wrapper.setProps({ worktrees: [relocatedWorktree] })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'relocated', relocatedWorktree.headOid)

  expect(wrapper.get('[data-index-row="5"]').attributes('data-worktree-path')).toBe(worktree.path)
  expect(surface.element.scrollTop).toBeLessThan(scrolled)
})

it('keeps the rail aligned to the HEAD lane with 18 WIP rows', async () => {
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
      commits, layout: layoutFor(commits.length), refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees, selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } },
  })
  const emitted = wrapper.emitted('railWidth')
  expect(emitted).toBeDefined()
  expect(emitted?.at(-1)).toEqual([GRAPH_COLUMN_DEFAULTS.graph])

  const uncommittedRows = wrapper.findAll('[data-uncommitted-row]')
  expect(uncommittedRows.length).toBe(worktrees.length)
  for (const row of uncommittedRows) {
    const style = (row.element as HTMLElement).style.gridTemplateColumns
    expect(style.startsWith(`${GRAPH_COLUMN_DEFAULTS.refs}px ${GRAPH_COLUMN_DEFAULTS.graph}px`)).toBe(true)
  }

  await wrapper.setProps({ worktrees: [] })
  expect(wrapper.emitted('railWidth')?.at(-1)).toEqual([GRAPH_COLUMN_DEFAULTS.graph])
})

it.each([false, true])('preserves million-row delayed WIP anchor and respects intervening focus movement: %s', async moveFocus => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'million-delayed', indexedCount: TOTAL, totalCount: TOTAL, isComplete: true } })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: TOTAL, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  let delayedPending = true
  let moveFocusOnUpdate = false
  let focusDestination: HTMLElement | null = null
  let resolveDelayed: (value: { status: 'ok'; data: number }) => void = () => { throw new Error('delayed lookup not started') }
  commands.getCommitPosition.mockImplementation(async (_path: string, _snapshot: string, sha: string) => {
    if (sha === commitAt(250_000).sha) {
      const result = await new Promise<{ status: 'ok'; data: number }>(resolve => { resolveDelayed = resolve })
      delayedPending = false
      return result
    }
    return { status: 'ok', data: Number.parseInt(sha, 16) }
  })
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: {
      repositoryKey: '/repo', contextKey: 'million-delayed', seedFilter: null,
      commits: Array.from({ length: 5000 }, (_, index) => commitAt(index)), layout: layoutFor(5000),
      refsBySha: new Map(), selectedSha: null, revealTarget: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [{ path: '/delayed', headOid: commitAt(250_000).sha, branchName: 'delayed', changeCount: 1, isCurrent: false }], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: {
        props: ['commit'],
        updated() {
          if (!moveFocusOnUpdate) return
          moveFocusOnUpdate = false
          focusDestination?.focus()
        },
        template: '<div :data-rendered-sha="commit.sha">{{ commit.summary }}</div>',
      },
    } },
  })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'million-delayed', commitAt(250_000).sha)
  expect(delayedPending).toBe(true)
  const fraction = 13.5
  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  const targetLogical = OLD_POSITION * INDEX_ROW_HEIGHT + fraction
  surface.element.scrollTop = physicalScroll(targetLogical, TOTAL, 560)
  await surface.trigger('scroll')
  await vi.advanceTimersByTimeAsync(160)

  expect(wrapper.get(`[data-index-row="${OLD_POSITION}"]`).text()).toContain(commitAt(OLD_POSITION).summary)
  const focusRow = wrapper.get<HTMLElement>(`[data-index-row="${OLD_POSITION}"]`)
  focusRow.element.focus()
  expect(document.activeElement?.getAttribute('data-index-row')).toBe(String(OLD_POSITION))

  const beforeDelayedScroll = surface.element.scrollTop
  await vi.advanceTimersByTimeAsync(160)
  expect(delayedPending).toBe(true)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(surface.element.scrollTop).toBe(beforeDelayedScroll)
  expect(logicalScroll(beforeDelayedScroll, TOTAL, 560) - OLD_POSITION * INDEX_ROW_HEIGHT).toBeCloseTo(fraction, 1)
  expect(wrapper.get(`[data-index-row="${OLD_POSITION}"]`).text()).toContain(commitAt(OLD_POSITION).summary)
  expect(document.activeElement).toBe(focusRow.element)
  focusDestination = surface.element
  moveFocusOnUpdate = moveFocus
  const focusSpy = vi.spyOn(HTMLElement.prototype, 'focus')

  resolveDelayed({ status: 'ok', data: 250_000 })
  await vi.advanceTimersByTimeAsync(160)

  expect(wrapper.get(`[data-index-row="${OLD_POSITION + 1}"]`).text()).toContain(commitAt(OLD_POSITION).summary)
  expect(delayedPending).toBe(false)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  if (moveFocus) {
    expect(moveFocusOnUpdate).toBe(false)
    expect(document.activeElement).toBe(focusDestination)
    expect(focusSpy).toHaveBeenCalledTimes(1)
    expect(focusSpy.mock.contexts).toEqual([focusDestination])
  } else {
    expect(document.activeElement?.getAttribute('data-index-row')).toBe(String(OLD_POSITION + 1))
    expect(focusSpy).toHaveBeenCalledWith({ preventScroll: true })
  }
  const newLogical = logicalScroll(surface.element.scrollTop, TOTAL + 1, 560)
  expect(newLogical - (OLD_POSITION + 1) * INDEX_ROW_HEIGHT).toBeCloseTo(fraction, 1)
})

it('resolves a late WIP HEAD through its indexed position without scanning the full cold seed', async () => {
  const sourceCount = 200_000
  const headPosition = 6000
  let resolveStatus: (value: { status: 'ok'; data: { refs: [], snapshot: string; indexedCount: number; totalCount: number; isComplete: boolean } }) => void = () => { throw new Error('status not requested') }
  commands.getCommitIndexStatus.mockImplementation(() => new Promise(resolve => { resolveStatus = resolve }))
  commands.getCommitPosition.mockResolvedValue({ status: 'ok', data: headPosition })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: sourceCount, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  const readIndices = new Set<number>()
  const commits = markRaw(new Proxy(Array.from({ length: sourceCount }, (_, index) => commitAt(index)), {
    get(target, key, receiver) {
      if (typeof key === 'string' && /^\d+$/.test(key)) readIndices.add(Number(key))
      return Reflect.get(target, key, receiver)
    },
  }))
  const worktree = { path: '/worker-beyond', headOid: commitAt(headPosition).sha, branchName: 'topic-6000', changeCount: 1, isCurrent: false }
  const wrapper = mount({ render: () => h(GcIndexedCommitGraph, {
    repositoryKey: '/repo', contextKey: 'cold-200k-seed', seedFilter: null,
    commits, layout: layoutFor(sourceCount), refsBySha: new Map(), selectedSha: null, revealTarget: { kind: 'worktree', path: worktree.path }, now: 0,
    widths: GRAPH_COLUMN_DEFAULTS, worktrees: [worktree], selectedWorktree: null,
    worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
  }) }, { global: { plugins: [createPinia()], stubs: { GcCommitGraphCanvas: true } } })
  await nextTick()
  expect(readIndices.size).toBeGreaterThan(0)
  expect(readIndices.size).toBeLessThanOrEqual(GRAPH_HOVER_NODE_LIMIT)
  expect(readIndices.has(headPosition)).toBe(false)
  expect(wrapper.findAll('[data-uncommitted-row]')).toHaveLength(0)
  readIndices.clear()
  resolveStatus({ status: 'ok', data: { refs: [], snapshot: 'late-head', indexedCount: sourceCount, totalCount: sourceCount, isComplete: true } })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'late-head', worktree.headOid)
  expect(wrapper.get(`[data-index-row="${headPosition}"]`).attributes('data-worktree-path')).toBe(worktree.path)
  const edgeRows = wrapper.getComponent(GcCommitGraphCanvas).props('edgeRows')
  const wipRows = edgeRows.filter(row => row.worktree === true)
  expect(wipRows).toHaveLength(1)
  expect(wipRows[0].edges).toHaveLength(1)
  expect(wipRows[0].edges[0].parentSha).toBe(worktree.headOid)
  expect(readIndices.size).toBeLessThanOrEqual(GRAPH_HOVER_NODE_LIMIT)
  expect(readIndices.has(sourceCount - 1)).toBe(false)
  expect(commands.getCommitRange.mock.calls.length).toBeGreaterThan(0)
  expect(commands.getCommitRange.mock.calls.every(([, { count }]) => count <= 1024)).toBe(true)
})

it('preserves manually scrolled anchor against reveal theft when an unrelated late group inserts above, then re-reveals for a new explicit target object', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'live', indexedCount: 50, totalCount: 50, isComplete: true } })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: 50, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => commitAt(start + offset)),
    layout: Array.from({ length: count }, (_, offset) => layoutAt(start + offset, offset)),
  } }))
  let latePending = true
  let resolveLate: (value: { status: 'ok'; data: number }) => void = () => { throw new Error('late lookup not started') }
  commands.getCommitPosition.mockImplementation(async (_path: string, _snapshot: string, sha: string) => {
    if (sha === commitAt(2).sha) {
      const result = await new Promise<{ status: 'ok'; data: number }>(resolve => { resolveLate = resolve })
      latePending = false
      return result
    }
    return { status: 'ok', data: Number.parseInt(sha, 16) }
  })
  const initialWorktree = { path: '/worker', headOid: commitAt(15).sha, branchName: 'topic', changeCount: 1, isCurrent: false }
  const lateWorktree = { path: '/late', headOid: commitAt(2).sha, branchName: 'late', changeCount: 1, isCurrent: false }
  const revealTarget1 = { kind: 'worktree' as const, path: initialWorktree.path }
  const wrapper = mount(GcIndexedCommitGraph, {
    attachTo: document.body,
    props: {
      repositoryKey: '/repo', contextKey: 'scroll-theft', seedFilter: null,
      commits: [commitAt(0)], layout: layoutFor(1),
      refsBySha: new Map(), selectedSha: null, revealTarget: revealTarget1, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [initialWorktree, lateWorktree], selectedWorktree: initialWorktree.path,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [createPinia()], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div :data-rendered-sha="commit.sha">{{ commit.summary }}</div>' },
    } },
  })
  await vi.advanceTimersByTimeAsync(160)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(commands.getCommitPosition).toHaveBeenCalledWith('/repo', 'live', lateWorktree.headOid)
  expect(latePending).toBe(true)
  expect(wrapper.get('[data-index-row="15"]').attributes('data-worktree-path')).toBe(initialWorktree.path)
  expect(wrapper.get('[data-index-row="15"]').attributes('data-selected')).toBe('true')

  const surface = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  expect(logicalScroll(surface.element.scrollTop, 51, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(14, 0)
  const manualScroll = 30 * INDEX_ROW_HEIGHT
  surface.element.scrollTop = manualScroll
  await surface.trigger('scroll')
  await vi.advanceTimersByTimeAsync(160)
  const beforeLateScroll = surface.element.scrollTop

  const focusRow = wrapper.get<HTMLElement>('[data-index-row="30"]')
  expect(focusRow.text()).toContain(commitAt(29).summary)
  focusRow.element.focus()
  await vi.advanceTimersByTimeAsync(160)
  expect(latePending).toBe(true)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(surface.element.scrollTop).toBe(beforeLateScroll)
  expect(document.activeElement).toBe(focusRow.element)

  resolveLate({ status: 'ok', data: 2 })
  await vi.advanceTimersByTimeAsync(160)

  expect(latePending).toBe(false)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(1)
  expect(wrapper.get('[data-index-row="31"]').text()).toContain(commitAt(29).summary)
  expect(document.activeElement?.getAttribute('data-index-row')).toBe('31')
  expect(surface.element.scrollTop).toBe(beforeLateScroll + INDEX_ROW_HEIGHT)
  expect(logicalScroll(surface.element.scrollTop, 52, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(31, 0)
  expect(logicalScroll(surface.element.scrollTop, 52, 560) / INDEX_ROW_HEIGHT).not.toBeCloseTo(16, 0)

  const revealTarget2 = { kind: 'worktree' as const, path: initialWorktree.path }
  expect(revealTarget2).toEqual(revealTarget1)
  expect(revealTarget2).not.toBe(revealTarget1)
  await wrapper.setProps({ revealTarget: revealTarget2 })
  await nextTick()

  expect(wrapper.get('[data-index-row="16"]').attributes('data-worktree-path')).toBe(initialWorktree.path)
  expect(surface.element.scrollTop).toBeLessThan(beforeLateScroll)
  expect(logicalScroll(surface.element.scrollTop, 52, 560) / INDEX_ROW_HEIGHT).toBeCloseTo(15, 0)
})
