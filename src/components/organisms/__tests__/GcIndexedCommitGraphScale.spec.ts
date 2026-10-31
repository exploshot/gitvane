import { createPinia } from 'pinia'
import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import { GRAPH_COLUMN_DEFAULTS } from '@/constants/graphWorkspace'
import { INDEX_COPY, INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS, INDEX_VISIBLE_ROW_PADDING } from '@/constants/indexedHistory'
import { INDEX_CACHE_LIMIT, INDEX_POLL_MS, INDEX_RANGE_LIMIT, INDEX_RECOVERY_MS, INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT, physicalScroll } from '@/composables/useIndexedHistory'
import { childCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({ getCommitIndexStatus: vi.fn(), getCommitIndexProgress: vi.fn(), getCommitRange: vi.fn(), getCommitPosition: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)
beforeEach(() => { vi.useFakeTimers(); vi.resetAllMocks() })
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

const COMMIT_COUNT = 1_186_094
const DEEP_ROW = 1_000_000
const VIEWPORT_HEIGHT = 560
const EXPECTED_MOUNTED_ROWS = Math.ceil(VIEWPORT_HEIGHT / INDEX_ROW_HEIGHT) + INDEX_VISIBLE_ROW_PADDING

it('keeps a busy history index out of the commit list and message centre', async () => {
  let attempts = 0
  commands.getCommitIndexStatus.mockImplementation(async () => {
    attempts += 1
    return attempts <= INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS
      ? { status: 'error', error: { code: 'history_index_retry', message: 'history index workers are busy; retry shortly' } }
      : { status: 'ok', data: { refs: [], snapshot: 'recovered', indexedCount: 1, totalCount: 1, isComplete: true } }
  })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: { snapshot: 'recovered', start: 0,
    layoutPending: false, indexedCount: 1, isComplete: true, nodes: [childCommit],
    layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }] } })
  const pinia = createPinia()
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'busy', seedFilter: null,
      commits: [], layout: [], refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [pinia], stubs: { GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div :data-commit-sha="commit.sha" />' } } },
  })
  await vi.advanceTimersByTimeAsync(INDEX_RECOVERY_MS * (INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS + 2))

  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(INDEX_TRANSIENT_STATUS_MAX_ATTEMPTS + 1)
  expect(wrapper.find(`[data-commit-sha="${childCommit.sha}"]`).exists()).toBe(true)
  expect(wrapper.text()).not.toContain(INDEX_COPY.indexUnavailable)
  expect(wrapper.text()).not.toContain(INDEX_COPY.retry)
  expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
  expect(useMessagesStore(pinia).items).toHaveLength(0)
})

it('seeks into million-commit history with bounded IPC ranges and mounted rows', async () => {
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'scale', indexedCount: 0, totalCount: COMMIT_COUNT, isComplete: false } })
  commands.getCommitIndexProgress.mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'scale', indexedCount: COMMIT_COUNT, totalCount: COMMIT_COUNT, isComplete: true } })
  commands.getCommitRange.mockImplementation(async (_path, { snapshot, start, count }) => ({ status: 'ok', data: {
    snapshot, start, layoutPending: false, indexedCount: COMMIT_COUNT, isComplete: true,
    nodes: Array.from({ length: count }, (_, offset) => ({ ...childCommit, sha: (start + offset).toString(16).padStart(40, '0'), parents: [], summary: `Commit ${start + offset}` })),
    layout: Array.from({ length: count }, (_, offset) => ({ sha: (start + offset).toString(16).padStart(40, '0'), row: offset, lane: 0, edges: [] })),
  } }))
  const pinia = createPinia()
  const tasks = useBackgroundTasksStore(pinia)
  const reported: number[] = []
  tasks.$onAction(action => { if (action.name === 'report') reported.push(action.args[1]) })
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'scale', seedFilter: null,
      commits: [childCommit], layout: [{ sha: childCommit.sha, row: 0, lane: 0, edges: [] }], refsBySha: new Map(), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [pinia], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit'], template: '<div :data-commit-sha="commit.sha" />' },
    } },
  })
  const indexing = () => tasks.tasks.filter(task => task.kind === 'indexing' && task.repoPath === '/repo')
  const viewport = wrapper.get<HTMLElement>('[data-ui="indexed-history-scroll"]')
  expect(viewport.attributes('data-repo-path')).toBe('/repo')
  expect(viewport.attributes('data-indexed-count')).toBe('0')
  expect(viewport.attributes('data-index-complete')).toBe('false')
  await vi.advanceTimersByTimeAsync(0)
  expect(indexing()).toHaveLength(1)
  expect(indexing()[0]?.progress).toEqual({ completed: 0, total: COMMIT_COUNT })
  await vi.advanceTimersByTimeAsync(INDEX_POLL_MS)
  const track = wrapper.get<HTMLElement>('[data-ui="indexed-history-track"]')
  expect(viewport.attributes('data-indexed-count')).toBe(String(COMMIT_COUNT))
  expect(viewport.attributes('data-index-complete')).toBe('true')
  expect(reported.length).toBeGreaterThan(0)
  const indexedCount = reported.at(-1)
  expect(indexedCount).toBe(COMMIT_COUNT)
  expect(indexedCount).toBeGreaterThan(DEEP_ROW)
  expect(indexing()).toHaveLength(0)
  expect(tasks.failures).toHaveLength(0)
  expect(track.attributes('style')).toContain(`height: ${INDEX_TRACK_LIMIT}px`)
  viewport.element.scrollTop = physicalScroll(DEEP_ROW * INDEX_ROW_HEIGHT, COMMIT_COUNT, VIEWPORT_HEIGHT)
  await viewport.trigger('scroll')
  await vi.advanceTimersByTimeAsync(250)
  const rows = wrapper.findAll('[data-index-row]')
  expect(rows.length).toBeGreaterThan(0)
  expect(rows.length).toBeLessThanOrEqual(EXPECTED_MOUNTED_ROWS)
  expect(wrapper.get(`[data-index-row="${DEEP_ROW}"]`).attributes('data-commit-sha')).toBe(DEEP_ROW.toString(16).padStart(40, '0'))
  const ranges = commands.getCommitRange.mock.calls
  expect(ranges.length).toBeGreaterThan(0)
  expect(ranges.some(([, { start, count }]) => start <= DEEP_ROW && start + count > DEEP_ROW)).toBe(true)
  expect(ranges.every(([, { count }]) => count > 0 && count <= INDEX_RANGE_LIMIT)).toBe(true)
  expect(ranges.reduce((total, [, { count }]) => total + count, 0)).toBeLessThanOrEqual(INDEX_CACHE_LIMIT)
  commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'ok', data: {
    refs: [], snapshot: 'small-update', indexedCount: COMMIT_COUNT, totalCount: COMMIT_COUNT + 1, isComplete: false,
  } })
  await wrapper.setProps({ contextKey: 'small-update' })
  await vi.advanceTimersByTimeAsync(0)
  expect(commands.getCommitIndexStatus).toHaveBeenCalledTimes(2)
  expect(indexing()).toHaveLength(0)
})

it('draws indexed rows with snapshot refs while repository refs are stale', async () => {
  const oldHead = { ...childCommit, sha: '1'.repeat(40), parents: [] }
  const newHead = { ...childCommit, sha: '2'.repeat(40), parents: [oldHead.sha] }
  const oldTopic = { ...childCommit, sha: '3'.repeat(40), parents: [] }
  const newTopic = { ...childCommit, sha: '4'.repeat(40), parents: [oldTopic.sha] }
  const oldBranch = { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch' as const,
    remoteName: null, targetSha: oldHead.sha, isHead: true, upstream: null, ahead: 0, behind: 0 }
  const oldTopicBranch = { ...oldBranch, name: 'topic', fullName: 'refs/heads/topic', targetSha: oldTopic.sha, isHead: false }
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    snapshot: 'new-rows', refs: [
      { fullName: oldBranch.fullName, targetSha: newHead.sha, isHead: true },
      { fullName: oldTopicBranch.fullName, targetSha: newTopic.sha, isHead: false },
    ],
    indexedCount: 4, totalCount: 4, isComplete: true,
  } })
  commands.getCommitRange.mockResolvedValue({ status: 'ok', data: {
    snapshot: 'new-rows', start: 0, indexedCount: 4, isComplete: true, layoutPending: false,
    nodes: [newHead, newTopic, oldHead, oldTopic], layout: [newHead, newTopic, oldHead, oldTopic].map((node, row) => ({ sha: node.sha, row, lane: 0, edges: [] })),
  } })
  const pinia = createPinia()
  const wrapper = mount(GcIndexedCommitGraph, {
    props: {
      repositoryKey: '/repo', contextKey: 'stale-refs', seedFilter: null,
      commits: [oldHead, oldTopic], layout: [oldHead, oldTopic].map((node, row) => ({ sha: node.sha, row, lane: 0, edges: [] })),
      refsBySha: new Map([[oldHead.sha, [oldBranch]], [oldTopic.sha, [oldTopicBranch]]]), selectedSha: null, now: 0,
      widths: GRAPH_COLUMN_DEFAULTS, worktrees: [], selectedWorktree: null,
      worktreeBranches: [], refActionPending: false, refActionError: null, pinnedRef: null, pinnedSha: null,
    },
    global: { plugins: [pinia], stubs: {
      GcCommitGraphCanvas: true,
      GcCommitGraphRow: { props: ['commit', 'refs'], template: '<div :data-commit-sha="commit.sha" :data-ref-count="refs.length" :data-head="refs.some(ref => ref.isHead)" :data-label="refs[0]?.name" />' },
    } },
  })
  await vi.advanceTimersByTimeAsync(250)
  expect(wrapper.get(`[data-commit-sha="${newHead.sha}"]`).attributes('data-head')).toBe('true')
  expect(wrapper.get(`[data-commit-sha="${newTopic.sha}"]`).attributes('data-label')).toBe('topic')
  expect(wrapper.get(`[data-commit-sha="${oldHead.sha}"]`).attributes('data-ref-count')).toBe('0')
  expect(wrapper.get(`[data-commit-sha="${oldTopic.sha}"]`).attributes('data-ref-count')).toBe('0')
  expect(wrapper.props('refsBySha').get(oldHead.sha)).toEqual([oldBranch])
})
